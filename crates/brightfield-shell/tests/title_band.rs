//! The unified title band: it leaves the window's own controls their corner on macOS, where the
//! window draws under a hidden title bar; there its empty stretch moves the window when dragged and
//! zooms it when double-clicked, as a title bar does, and elsewhere it leaves both to the window's
//! own title bar; its name opens the open Protocol's Name and Location fields, which are not drawn
//! at rest; and it carries Share and Run, quiet and with no key at rest, each naming its key on
//! hover and, where it cannot act, the sentence that says why. At rest it says nothing of the
//! Protocol's runs. A run under way, the runs that land, and Run as the filled button are driven
//! in `run_control.rs`, which has a runner to give a window.

use crate::support::scenes;

use crate::support::harness::button;
use brightfield_keys::{keys_label, Availability, KeyPlatform};
use brightfield_shell::menu_bar::MenuHost;
use brightfield_shell::window::{
    run_status_words, Filled, PlaceField, KEYS_HINT, KEYS_HINT_STATUS_ID, NAME_CONTROL_NAME,
    RUN_LABEL, RUN_PROTOCOL, RUN_STATUS_ID,
};
use brightfield_workbench::arrangement::{STATUS_BAND, TITLE_BAND};
use scenes::Window;

/// A point on the title band's empty stretch: left of Share, clear of the tabs the band draws
/// after its name.
fn on_the_stretch(win: &Window) -> egui::Pos2 {
    let band = win
        .app
        .region_rect(TITLE_BAND)
        .expect("the title band was drawn");
    let share = win
        .app
        .share_control_rect()
        .expect("the title band drew Share");
    let at = egui::pos2(share.left() - 24.0, band.center().y);
    assert!(
        win.app
            .ribbon_tab_rects()
            .iter()
            .all(|(_, tab)| tab.right() < at.x),
        "{at:?} is on a tab, not on the stretch"
    );
    at
}

/// The key the registry binds `longname` to, as this host writes it.
fn key_of(longname: &str) -> String {
    let keys = brightfield_keys::registry()
        .iter()
        .find(|v| v.longname == longname)
        .and_then(brightfield_keys::VerbEntry::primary_key)
        .unwrap_or_else(|| panic!("the registry binds no key to {longname}"));
    keys_label(keys, KeyPlatform::host())
}

/// The title band's name, where the last frame drew it.
fn name_rect(win: &Window) -> egui::Rect {
    win.app
        .title_name_rect()
        .expect("the title band drew the document's name")
}

/// Every text drawn with the pointer at rest on `at`, its hover text among them.
fn hover_words(win: &mut Window, at: egui::Pos2) -> Vec<String> {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        win.ctx
            .style_mut_of(theme, |style| style.interaction.tooltip_delay = 0.0);
    }
    win.run(vec![vec![egui::Event::PointerMoved(at)]]);
    win.run(vec![Vec::new(); 6]);
    win.drawn.iter().map(|(_, t)| t.clone()).collect()
}

fn started_a_drag(win: &Window) -> bool {
    win.viewport_commands
        .iter()
        .any(|c| matches!(c, egui::ViewportCommand::StartDrag))
}

fn zoomed(win: &Window) -> bool {
    win.viewport_commands
        .iter()
        .any(|c| matches!(c, egui::ViewportCommand::Maximized(true)))
}

#[cfg(target_os = "macos")]
#[test]
fn the_title_band_leaves_the_window_controls_their_corner() {
    use brightfield_workbench::arrangement::WINDOW_CONTROLS_INSET;
    let mut win = scenes::data_file();
    // The mark is drawn off the door on either host; on a host with no menu bar it opens the
    // menus, and it stands in the same place.
    let home = win.app.mark_rect().expect("the title band drew the mark");
    assert!(
        home.left() >= WINDOW_CONTROLS_INSET,
        "the mark at {home:?} sits under the window's controls, which end at {WINDOW_CONTROLS_INSET}"
    );
    win.app.set_menu_host(MenuHost::Mark);
    win.settle();
    let mark = win.app.mark_rect().expect("the title band drew the mark");
    assert!(mark.left() >= WINDOW_CONTROLS_INSET, "{mark:?}");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn where_the_window_keeps_its_title_bar_the_band_moves_nothing() {
    let mut win = scenes::data_file();
    let at = on_the_stretch(&win);
    win.viewport_commands.clear();
    win.run(vec![
        vec![egui::Event::PointerMoved(at), button(at, true)],
        vec![egui::Event::PointerMoved(at + egui::vec2(40.0, 4.0))],
        vec![button(at + egui::vec2(40.0, 4.0), false)],
        vec![button(at + egui::vec2(40.0, 4.0), true)],
        vec![button(at + egui::vec2(40.0, 4.0), false)],
    ]);
    assert!(
        !started_a_drag(&win) && !zoomed(&win),
        "{:?}",
        win.viewport_commands
    );
}

#[test]
fn the_inset_is_the_window_controls_corner_on_macos_and_nothing_elsewhere() {
    let inset = brightfield_shell::title_band::controls_inset();
    if cfg!(target_os = "macos") {
        // The close, minimise and zoom buttons end 69 points in.
        assert!(inset > 69.0, "{inset}");
    } else {
        assert_eq!(inset, 0.0);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_drag_on_the_title_bands_empty_stretch_moves_the_window() {
    let mut win = scenes::data_file();
    let at = on_the_stretch(&win);
    win.viewport_commands.clear();
    win.run(vec![
        vec![egui::Event::PointerMoved(at), button(at, true)],
        vec![egui::Event::PointerMoved(at + egui::vec2(12.0, 0.0))],
        vec![egui::Event::PointerMoved(at + egui::vec2(40.0, 4.0))],
        vec![button(at + egui::vec2(40.0, 4.0), false)],
    ]);
    assert!(
        started_a_drag(&win),
        "a drag on the band asked the window to move: {:?}",
        win.viewport_commands
    );
    assert!(!zoomed(&win), "a drag is not a zoom");
}

#[cfg(target_os = "macos")]
#[test]
fn a_double_click_on_the_title_bands_empty_stretch_zooms_the_window() {
    let mut win = scenes::data_file();
    let at = on_the_stretch(&win);
    win.viewport_commands.clear();
    win.run(vec![
        vec![egui::Event::PointerMoved(at), button(at, true)],
        vec![button(at, false)],
        vec![button(at, true)],
        vec![button(at, false)],
    ]);
    assert!(
        zoomed(&win),
        "a double-click on the band zoomed the window: {:?}",
        win.viewport_commands
    );
    assert!(
        !started_a_drag(&win),
        "a click that does not move is no drag"
    );
}

#[test]
fn a_press_on_the_mark_or_the_name_moves_nothing() {
    let mut win = scenes::data_file();
    let mark = win.app.mark_rect().expect("the mark");
    let name = name_rect(&win);
    for at in [mark.center(), name.right_center() - egui::vec2(4.0, 0.0)] {
        win.viewport_commands.clear();
        win.run(vec![
            vec![egui::Event::PointerMoved(at), button(at, true)],
            vec![egui::Event::PointerMoved(at + egui::vec2(30.0, 0.0))],
            vec![button(at + egui::vec2(30.0, 0.0), false)],
        ]);
        assert!(
            !started_a_drag(&win),
            "a press at {at:?} on a control moved the window"
        );
        win.key(egui::Key::Escape);
    }
}

/// **At rest the band draws the name and no field. A press on the name opens the Name and
/// Location fields in the band, the name's ready to type in, and Escape closes both.**
#[test]
fn pressing_the_name_opens_both_fields_and_escape_closes_them() {
    let mut win = scenes::data_file();
    let band = win.app.region_rect(TITLE_BAND).expect("the title band");
    let name = name_rect(&win);
    assert!(
        band.contains_rect(name),
        "the name at {name:?} left {band:?}"
    );
    assert_eq!(
        win.app.title_place_rects(),
        None,
        "the fields are drawn at rest"
    );
    assert_eq!(win.app.place_field(), None);
    assert!(
        win.app
            .named_controls()
            .iter()
            .any(|c| c.rect == name && c.name == win.app.title()),
        "the name is not among the band's named controls"
    );

    win.click(name.center());
    win.settle();
    assert_eq!(
        win.app.place_field(),
        Some(PlaceField::Name),
        "a press on the name did not open the name's field"
    );
    let place = win
        .app
        .title_place_rects()
        .expect("the band drew the open fields");
    for (what, rect) in [("name", place.name), ("location", place.location)] {
        let rect = rect.unwrap_or_else(|| panic!("the {what} field fits a wide window"));
        assert!(
            band.contains_rect(rect),
            "the {what} field at {rect:?} lies outside the title band {band:?}"
        );
    }
    let (field, location) = (place.name.unwrap(), place.location.unwrap());
    assert!(
        location.left() >= field.right(),
        "the name reads before the folder it is kept in: {place:?}"
    );
    let share = win.app.share_control_rect().expect("Share");
    assert!(
        location.right() <= share.left(),
        "the Location field at {location:?} runs into Share at {share:?}"
    );
    for (pick, tab) in win.app.ribbon_tab_rects() {
        assert!(
            tab.right() <= field.left(),
            "{pick:?} at {tab:?} reaches the open name field at {field:?}"
        );
    }

    win.key(egui::Key::Escape);
    win.settle();
    assert_eq!(win.app.place_field(), None, "Escape left a field open");
    assert_eq!(
        win.app.title_place_rects(),
        None,
        "Escape left the fields drawn"
    );
}

/// **A press on the name while its fields are open closes them, as a press anywhere outside them
/// does, and does not open them again.**
#[test]
fn a_press_on_the_name_while_the_fields_are_open_closes_them() {
    let mut win = scenes::data_file();
    win.key(egui::Key::F2);
    win.settle();
    assert_eq!(
        win.app.place_field(),
        Some(PlaceField::Name),
        "F2 opened it"
    );
    win.click(name_rect(&win).center());
    win.settle();
    assert_eq!(
        win.app.place_field(),
        None,
        "the press that closed the fields opened them again"
    );
    // And the next press opens them.
    win.click(name_rect(&win).center());
    win.settle();
    assert_eq!(win.app.place_field(), Some(PlaceField::Name));
}

/// **A single-frame click on the name while its fields are open closes them without reopening
/// them, and pressing on the open name and dragging off clears the guard so the next click opens
/// them again.**
#[test]
fn a_single_frame_click_on_the_open_name_closes_its_fields() {
    let mut win = scenes::data_file();
    win.key(egui::Key::F2);
    win.settle();
    assert_eq!(
        win.app.place_field(),
        Some(PlaceField::Name),
        "F2 opened the fields"
    );

    let at = name_rect(&win).center();
    win.run(vec![vec![
        egui::Event::PointerMoved(at),
        button(at, true),
        button(at, false),
    ]]);
    win.settle();
    assert_eq!(
        win.app.place_field(),
        None,
        "a single-frame click on the open name reopened its fields"
    );
    assert_eq!(
        win.app.title_place_rects(),
        None,
        "a single-frame click left the fields drawn"
    );

    // Reopen, press on the name, drag off before releasing (no click), close with Escape, then
    // click the name again: the temporary press-closing guard must have been cleared on release
    // so the next click opens the fields.
    win.key(egui::Key::F2);
    win.settle();
    assert_eq!(win.app.place_field(), Some(PlaceField::Name));
    let at = name_rect(&win).center();
    let away = at + egui::vec2(0.0, 120.0);
    win.run(vec![
        vec![egui::Event::PointerMoved(at)],
        vec![button(at, true)],
        vec![egui::Event::PointerMoved(away)],
        vec![button(away, false)],
    ]);
    win.key(egui::Key::Escape);
    win.settle();
    assert_eq!(win.app.place_field(), None, "Escape closed the fields");
    win.click(name_rect(&win).center());
    win.settle();
    assert_eq!(
        win.app.place_field(),
        Some(PlaceField::Name),
        "a click after dragging off the open name did not open the fields"
    );
}

/// **The fields open over one Protocol are closed when another document takes the window**, so
/// what was typed for one is not entered against the other.
#[test]
fn the_fields_are_closed_again_after_a_document_swap() {
    let mut win = scenes::data_file();
    win.key(egui::Key::F2);
    win.settle();
    assert_eq!(win.app.place_field(), Some(PlaceField::Name));
    let before = win.app.title();
    let other = scenes::scratch()
        .join("input")
        .join(format!("title-band-swap-{}.csv", std::process::id()));
    std::fs::create_dir_all(other.parent().expect("a parent")).expect("the folder");
    std::fs::write(&other, "alpha,beta,gamma\n1,2,x\n3,4,y\n").expect("the file writes");
    win.open_path(&other);
    win.settle();
    let _ = std::fs::remove_file(&other);
    assert_ne!(
        win.app.title(),
        before,
        "the other file did not take the window"
    );
    assert_eq!(
        win.app.place_field(),
        None,
        "the field open over the last document is open over this one"
    );
    assert_eq!(win.app.title_place_rects(), None);
}

/// **The name's hover says what a press does, with the key that does the same.**
#[test]
fn the_names_hover_says_what_a_press_does_and_its_key() {
    let mut win = scenes::data_file();
    let at = name_rect(&win).center();
    let words = hover_words(&mut win, at);
    assert!(
        words.iter().any(|w| w == NAME_CONTROL_NAME),
        "the name's hover does not say {NAME_CONTROL_NAME:?}: {words:?}"
    );
    let key = key_of("rename-protocol");
    assert!(words.contains(&key), "the hover names no {key}: {words:?}");
}

#[test]
fn the_front_door_draws_no_protocols_place() {
    let mut win = scenes::door();
    assert!(win.app.front_door_is_live());
    assert_eq!(win.app.title_place_rects(), None);
    // Nor does its name open one: there is no Protocol to rename.
    win.click(name_rect(&win).center());
    win.settle();
    assert_eq!(win.app.place_field(), None);
    assert_eq!(win.app.title_place_rects(), None);
}

#[test]
fn the_pane_header_keeps_the_crumbs_below_the_name() {
    let mut win = scenes::data_file();
    // A Protocol made from a data file opens on its table's grid, which its
    // pane header names after the table it reads.
    let crumbs = win.app.header_crumbs();
    assert!(crumbs.len() > 1, "the pane header kept a trail: {crumbs:?}");
    assert_eq!(
        crumbs.last().map(String::as_str),
        win.table.as_deref(),
        "{crumbs:?}"
    );
    let header = win
        .app
        .pane_header()
        .expect("the canvas drew a pane header");
    let title = win.app.region_rect(TITLE_BAND).expect("the title band");
    for (crumb, rect) in &header.crumbs {
        assert!(
            !title.intersects(*rect),
            "the crumb {crumb:?} at {rect:?} is in the title band {title:?}"
        );
    }
    let name = name_rect(&win);
    assert!(
        title.contains_rect(name),
        "the name at {name:?} left the title band"
    );
    // Switching to its dashboard updates the trail to end on "dashboard".
    win.press("cmd-alt-c");
    let dashboard_crumbs = win.app.header_crumbs();
    assert_eq!(
        dashboard_crumbs.last().map(String::as_str),
        Some("dashboard"),
        "{dashboard_crumbs:?}"
    );
}

#[test]
fn on_a_narrow_window_the_place_fields_keep_off_the_mark() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(560.0, 820.0));
    win.settle();
    let mark = win.app.mark_rect().expect("the mark");
    let name = name_rect(&win);
    // Open the fields through the name, and then the Location field, the widest the band draws,
    // if its link is drawn.
    win.click(name.center());
    win.settle();
    if let Some(location) = win.app.title_place_rects().and_then(|p| p.location) {
        win.click(location.right_center() - egui::vec2(4.0, 0.0));
        win.settle();
    }
    let place = win.app.title_place_rects().expect("the open fields");
    let drawn: Vec<egui::Rect> = [place.name, place.location, place.choose]
        .into_iter()
        .flatten()
        .collect();
    assert!(!drawn.is_empty(), "an open field is drawn: {place:?}");
    for rect in drawn {
        assert!(
            rect.left() > mark.right(),
            "a place field at {rect:?} covers the mark at {mark:?}"
        );
        assert!(
            rect.left() >= name.right(),
            "a place field at {rect:?} covers the name at {name:?}"
        );
    }
    // The mark still takes its click: it goes home.
    win.key(egui::Key::Escape);
    win.click(mark.center());
    assert!(win.app.front_door_is_live(), "the mark took the click home");
}

/// Every text the next frame draws inside `rect`, with the pointer at `pointer` when one is given.
fn text_in(win: &mut Window, rect: egui::Rect, pointer: Option<egui::Pos2>) -> Vec<String> {
    win.run(vec![pointer
        .map(egui::Event::PointerMoved)
        .into_iter()
        .collect()]);
    win.drawn
        .iter()
        .filter(|(r, _)| rect.expand(1.0).contains_rect(*r))
        .map(|(_, t)| t.clone())
        .collect()
}

/// **A Protocol's title band offers Run at its right end. At rest it is not the filled button and
/// draws no key: its hover names the key that runs it.**
///
/// A data file's Protocol ran as it opened and holds nothing unsaved, so no line of the rule
/// fills a button. The key is the one the registry binds, as the platform writes it, so a
/// rebinding cannot leave the hover naming a key that no longer runs.
#[test]
fn run_at_rest_draws_no_key_and_its_hover_names_it() {
    let mut win = scenes::data_file();
    let band = win.app.region_rect(TITLE_BAND).expect("the title band");
    let run = win.app.run_control_rect().expect("the title band drew Run");
    assert!(
        band.contains_rect(run),
        "Run at {run:?} lies outside the band {band:?}"
    );
    let share = win.app.share_control_rect().expect("Share");
    assert!(
        share.right() <= run.left(),
        "Share at {share:?} does not stand before Run at {run:?}"
    );
    let name = name_rect(&win);
    assert!(
        name.right() <= share.left(),
        "the name at {name:?} runs into Share at {share:?}"
    );
    assert!(
        win.app
            .named_controls()
            .iter()
            .any(|c| c.name == RUN_LABEL && c.rect == run),
        "Run is not among the band's named controls"
    );
    assert_eq!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(Availability::Available)
    );
    assert_eq!(
        win.app.filled_button(),
        Filled::None,
        "a file just opened fills a button"
    );
    let key = keys_label("cmd-enter", KeyPlatform::host());
    assert_eq!(key, key_of(RUN_PROTOCOL));
    let share_key = key_of("share");
    let words = text_in(&mut win, band, None);
    assert!(words.iter().any(|w| w == RUN_LABEL), "Run reads {words:?}");
    assert!(
        !words.contains(&key) && !words.contains(&share_key),
        "the band shows a key at rest: {words:?}"
    );
    let words = hover_words(&mut win, run.center());
    assert!(
        words.contains(&key),
        "Run's hover names no {key}: {words:?}"
    );
}

/// A data file just dropped, with nothing saved: the housing sample, copied where the test may
/// write beside it.
fn dropped_file(name: &str) -> Window {
    let folder = scenes::scratch()
        .join("input")
        .join(format!("title-band-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("an input folder");
    let csv = folder.join("california_housing_sample.csv");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv"),
        &csv,
    )
    .expect("the fixture copies");
    let boot = brightfield_shell::window::Boot::data_file(&csv.to_string_lossy())
        .expect("the housing sample opens");
    Window::open(boot)
}

/// Every key held with a modifier that a command is bound to, as this host writes it. A key
/// pressed alone is left out, since a column's name or a cell may be that letter or sign.
fn chords() -> Vec<String> {
    const MODIFIERS: [&str; 4] = ["cmd-", "ctrl-", "alt-", "shift-"];
    brightfield_keys::registry()
        .iter()
        .flat_map(|verb| verb.binding_specs.iter().map(|b| b.keystrokes))
        .filter(|keys| !keys.contains(' ') && MODIFIERS.iter().any(|m| keys.starts_with(m)))
        .map(|keys| keys_label(keys, KeyPlatform::host()))
        .collect()
}

/// Each chord the next frame draws anywhere in the window, with where it drew it. The pointer
/// is outside the window, so no hover text is among them.
fn chords_drawn(win: &mut Window) -> Vec<(egui::Rect, String)> {
    let chords = chords();
    win.run(vec![vec![egui::Event::PointerGone], Vec::new()]);
    win.drawn
        .iter()
        .filter(|(_, text)| chords.contains(text))
        .cloned()
        .collect()
}

/// **The first screen draws no key at rest.** A data file just dropped fills no button, and
/// nothing the window draws is a command's key: not Run or Share, not the switcher's Grid and
/// Chart, not New chart. Each still names its key under the pointer.
///
/// Read off every text the frame painted and held against every chord the registry binds, so a
/// control added to this screen with its key drawn fails here without being named. The second
/// test below shows the reading finds a key that is drawn.
#[test]
fn the_first_screen_draws_no_key_at_rest() {
    let mut win = dropped_file("no-key");
    assert_eq!(
        win.app.filled_button(),
        Filled::None,
        "a file just dropped fills a button"
    );
    let drawn = chords_drawn(&mut win);
    assert!(
        drawn.is_empty(),
        "the first screen draws keys at rest: {drawn:?}"
    );

    // The controls that showed a key name it on hover instead.
    let header = win
        .app
        .pane_header()
        .expect("the grid drew its pane header")
        .clone();
    assert_eq!(
        header.option_tips,
        ["Grid", "Chart"],
        "the switcher's options do not each name a key on hover"
    );
    let chart = header
        .options
        .iter()
        .find(|(label, _)| label == "Chart")
        .map(|(_, rect)| *rect)
        .expect("the switcher drew Chart");
    let chart_key = key_of(brightfield_keys::activity::SHOW_CHART);
    let words = hover_words(&mut win, chart.center());
    assert!(
        words.contains(&chart_key),
        "Chart's hover names no {chart_key}: {words:?}"
    );
    let new_chart = win
        .app
        .new_chart_button_drawn()
        .expect("the grid's header drew New chart")
        .clone();
    let new_chart_key = key_of(brightfield_keys::activity::NEW_CHART);
    assert!(
        new_chart.tooltip.contains(&new_chart_key),
        "New chart's hover names no {new_chart_key}: {}",
        new_chart.tooltip
    );
}

/// **With Run filled, Run's key is the one key the screen draws.** Saved and not yet run, the
/// dropped file's Protocol owes a run, so Run is the filled button and carries its key, and no
/// other control draws one.
#[test]
fn with_run_filled_only_run_draws_a_key() {
    let mut win = dropped_file("run-key");
    let ctx = win.ctx.clone();
    let saved = win.app.save_protocol(&ctx);
    assert!(matches!(saved, Some(Ok(_))), "the Save failed: {saved:?}");
    win.settle();
    assert_eq!(
        win.app.filled_button(),
        Filled::Run,
        "a saved Protocol not yet run does not fill Run"
    );
    let run = win.app.run_control_rect().expect("the title band drew Run");
    let drawn = chords_drawn(&mut win);
    let key = key_of(RUN_PROTOCOL);
    assert_eq!(
        drawn
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>(),
        [key.as_str()],
        "the screen draws other keys than the filled Run's: {drawn:?}"
    );
    assert!(
        run.expand(1.0).contains_rect(drawn[0].0),
        "the key at {:?} is not on Run at {run:?}",
        drawn[0].0
    );
}

/// **The front door draws neither Run nor the progress readout, fills no button, and draws no
/// status band**: it holds no Protocol to run and no document to count.
#[test]
fn the_front_door_draws_no_run_no_activity_and_no_status_band() {
    let win = scenes::door();
    assert_eq!(win.app.run_control_rect(), None);
    assert_eq!(win.app.activity_area_rect(), None);
    assert_eq!(win.app.filled_button(), Filled::None);
    assert_eq!(win.app.region_rect(STATUS_BAND), None);
    assert!(
        !win.drawn.iter().any(|(_, text)| text == KEYS_HINT),
        "the door draws the status band's keys hint"
    );
}

/// **Over a shipped start, Run is greyed, and pointing at it says the sentence its needs
/// declare**, the same sentence the palette and the menus give.
#[test]
fn on_a_shipped_start_run_is_greyed_with_its_declared_sentence() {
    let mut win = scenes::crosswalk();
    let Some(Availability::Missing(sentence)) = win.app.availability_of(RUN_PROTOCOL) else {
        panic!("Run can act over a shipped start");
    };
    let run = win
        .app
        .run_control_rect()
        .expect("the band drew Run, greyed");
    win.run(vec![vec![egui::Event::PointerMoved(run.center())]]);
    let screen = win.screen;
    let words = text_in(&mut win, screen, Some(run.center()));
    assert!(
        words.iter().any(|w| w.contains(&sentence)),
        "pointing at greyed Run did not say {sentence:?}: {words:?}"
    );
    // Taking it runs nothing.
    win.click(run.center());
    assert!(!win.app.run_in_progress(), "a greyed Run started a run");
}

/// **At rest the title band says nothing of the Protocol's runs, and the status band says how
/// the last one went.** A data file's Protocol runs as it opens, so the window has a last run to
/// tell of. The title band draws no progress readout and none of the run's words, and the status
/// band's run status reads them. A run under way is drawn in the title band, which
/// `run_control.rs` drives.
#[test]
fn at_rest_the_title_band_says_nothing_of_the_last_run_and_the_status_band_tells_it() {
    let mut win = scenes::data_file();
    let last = win
        .app
        .last_run()
        .expect("a data file's Protocol ran as it opened");
    assert_eq!(
        win.app.activity_area_rect(),
        None,
        "the band drew the activity area at rest"
    );
    let band = win.app.region_rect(TITLE_BAND).expect("the title band");
    let words = text_in(&mut win, band, None);
    assert!(
        !words.contains(&last.when) && !words.contains(&last.age),
        "the band tells of the last run at rest: {words:?}"
    );
    let want = run_status_words(&last);
    assert!(
        want.starts_with("Ran "),
        "the run a data file opens with reads {want:?}"
    );
    assert!(
        !words.contains(&want),
        "the title band tells of the last run at rest: {words:?}"
    );
    let run_status = win
        .app
        .rail()
        .rects
        .iter()
        .find(|(id, _)| *id == RUN_STATUS_ID)
        .map(|(_, rect)| *rect)
        .expect("the status band drew its run status");
    assert_eq!(
        text_in(&mut win, run_status, None),
        [want],
        "the status band's run status does not say how the last run went"
    );
}

/// **The status band names the key that lists the keys only where that key acts.** `?` opens
/// the sheet where no field has the keyboard and no overlay is open, so the hint is drawn at
/// rest, is gone while the name's field takes the typing and while the palette is open, and
/// comes back when each closes.
#[test]
fn the_keys_hint_is_not_drawn_while_a_field_or_an_overlay_takes_the_keys() {
    fn hinted(win: &Window) -> bool {
        let listed = win.app.rail().drawn.contains(&KEYS_HINT_STATUS_ID);
        let drawn = win.drawn.iter().any(|(_, text)| text == KEYS_HINT);
        assert_eq!(
            listed, drawn,
            "the band records the keys hint and the frame's words disagree"
        );
        drawn
    }

    let mut win = scenes::data_file();
    assert!(hinted(&win), "at rest the band does not say {KEYS_HINT:?}");
    let band = win.app.region_rect(STATUS_BAND).expect("the status band");
    let hint = win
        .app
        .rail()
        .rects
        .iter()
        .find(|(id, _)| *id == KEYS_HINT_STATUS_ID)
        .map(|(_, rect)| *rect)
        .expect("the band recorded where the hint drew");
    assert!(
        band.right() - hint.right() < 24.0,
        "the hint at {hint:?} is not at the right end of the band {band:?}"
    );
    assert!(
        !win.app
            .named_controls()
            .iter()
            .any(|c| c.rect.intersects(hint)),
        "the hint is a control, where it is words to read"
    );

    let name = name_rect(&win);
    win.click(name.center());
    win.settle();
    assert_eq!(win.app.place_field(), Some(PlaceField::Name));
    assert!(
        !hinted(&win),
        "the band says {KEYS_HINT:?} while the name's field takes the typing"
    );
    win.key(egui::Key::Escape);
    win.settle();
    assert_eq!(win.app.place_field(), None, "Escape left a field open");
    assert!(
        hinted(&win),
        "the hint did not come back with the field shut"
    );

    win.press("cmd-shift-p");
    assert_eq!(win.app.open_overlay(), Some("palette"));
    assert!(
        !hinted(&win),
        "the band says {KEYS_HINT:?} under an open palette"
    );
    win.key(egui::Key::Escape);
    win.settle();
    assert_eq!(win.app.open_overlay(), None, "Escape left the palette open");
    assert!(
        hinted(&win),
        "the hint did not come back with the palette shut"
    );
}

/// **On a narrow window the name, Share and Run stay whole in the band, and the tabs are what is
/// cut**: none reaches Share.
#[test]
fn on_a_narrow_window_the_name_share_and_run_stay_and_the_tabs_are_cut() {
    let mut win = scenes::data_file();
    let wide_tabs = win.app.ribbon_tab_rects().len();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(560.0, 820.0));
    win.settle();
    let band = win.app.region_rect(TITLE_BAND).expect("the title band");
    let run = win
        .app
        .run_control_rect()
        .expect("Run is drawn at any width");
    let share = win
        .app
        .share_control_rect()
        .expect("Share is drawn at any width");
    let name = name_rect(&win);
    for (what, rect) in [("Run", run), ("Share", share), ("the name", name)] {
        assert!(
            band.contains_rect(rect),
            "{what} at {rect:?} is cut by the band {band:?}"
        );
    }
    assert!(
        name.right() <= share.left() && share.right() <= run.left(),
        "the name {name:?}, Share {share:?} and Run {run:?} overlap"
    );
    let tabs = win.app.ribbon_tab_rects();
    assert!(
        tabs.len() <= wide_tabs,
        "a narrow band drew more tabs than a wide one"
    );
    for (pick, tab) in tabs {
        assert!(
            tab.left() >= name.right() && tab.right() <= share.left(),
            "{pick:?} at {tab:?} runs into the name {name:?} or Share {share:?}"
        );
    }
}

/// **On a band too narrow for its tabs the contextual tab gives up its node's name before any
/// tab is cut**, and takes it back when the band has the room. The pane's header names the node
/// too, so nothing is lost with it.
#[test]
fn the_contextual_tab_gives_up_its_nodes_name_before_a_tab_is_cut() {
    let mut win = dropped_file("short-tab");
    let contextual = |win: &Window| {
        let (_, rect) = *win
            .app
            .ribbon_tab_rects()
            .last()
            .expect("the band drew its tabs");
        win.app
            .named_controls()
            .iter()
            .find(|c| c.rect == rect)
            .map(|c| c.name.clone())
            .expect("the contextual tab is a named control")
    };
    let whole = contextual(&win);
    assert!(
        whole.contains(" \u{b7} "),
        "a roomy band's contextual tab names no node: {whole}"
    );
    assert!(!win.app.ribbon_tabs_cut(), "a roomy band cuts its tabs");

    let wide = win.screen;
    win.screen = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::Vec2::from(brightfield_workbench::MIN_WINDOW_SIZE),
    );
    win.settle();
    let short = contextual(&win);
    assert!(
        short != whole && whole.starts_with(&short),
        "at the smallest window the contextual tab reads {short:?}, of {whole:?}"
    );
    assert!(
        !win.app.ribbon_tabs_cut(),
        "the tabs are cut though the contextual tab gave up its node's name"
    );

    win.screen = wide;
    win.settle();
    assert_eq!(
        contextual(&win),
        whole,
        "the node's name did not come back with the room"
    );
}

/// The spec file a chart was composed from is offered on the hover of the
/// title band's name, by its file name alone.
#[test]
fn the_title_bands_name_offers_the_spec_file_on_hover() {
    let win = scenes::data_file();
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("a Protocol made from a data file composes a spec file");
    let name = spec.file_name().expect("a file name").to_string_lossy();
    assert_eq!(win.app.document_source_about().as_deref(), Some(&*name));
}

/// On a narrow window over the graph with the Name and Location fields open,
/// the flow toggle gives way before the Protocol's name field loses the room
/// the title band keeps for it, and comes back once the band is wide enough
/// for both.
#[test]
fn on_a_narrow_graph_window_the_flow_toggle_does_not_take_the_name_fields_room() {
    let mut win = scenes::data_file();
    assert!(win.graph_to_canvas(), "the graph took the canvas");
    let wide = win.screen;
    let flow_toggle = |win: &Window| {
        win.app
            .named_controls()
            .iter()
            .find(|c| c.name.starts_with("flow:"))
            .map(|c| c.rect)
    };
    assert!(
        flow_toggle(&win).is_some(),
        "a wide graph window draws the flow toggle"
    );
    win.key(egui::Key::F2);
    win.settle();
    assert_eq!(
        win.app.place_field(),
        Some(PlaceField::Name),
        "F2 opened the name field"
    );

    for width in (560..=1100).step_by(30) {
        win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width as f32, 820.0));
        win.settle();
        let band = win.app.region_rect(TITLE_BAND).expect("the title band");
        let run = win.app.run_control_rect().expect("Run");
        let place = win.app.title_place_rects().expect("the open fields");
        let name = place.name.unwrap_or_else(|| {
            panic!("the Protocol's name field vanished at width {width}: {place:?}")
        });
        assert!(
            band.contains_rect(name),
            "name at {name:?} left the band {band:?} at width {width}"
        );
        assert!(
            name.right() <= run.left(),
            "name at {name:?} reaches Run at {run:?} at width {width}"
        );
        for (pick, tab) in win.app.ribbon_tab_rects() {
            assert!(
                tab.right() <= name.left(),
                "{pick:?} at {tab:?} reaches name at {name:?} at width {width}"
            );
        }
        if let Some(toggle) = flow_toggle(&win) {
            assert!(
                name.right() <= toggle.left(),
                "name at {name:?} reaches flow toggle at {toggle:?} at width {width}"
            );
            assert!(
                toggle.right() <= run.left(),
                "flow toggle at {toggle:?} reaches Run at {run:?} at width {width}"
            );
        }
    }

    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(560.0, 820.0));
    win.settle();
    assert_eq!(
        flow_toggle(&win),
        None,
        "at 560pt the flow toggle gives way to keep the name field's room"
    );
    assert!(
        win.app.title_place_rects().and_then(|p| p.name).is_some(),
        "at 560pt the name field stays drawn"
    );

    win.screen = wide;
    win.settle();
    assert!(
        flow_toggle(&win).is_some(),
        "the flow toggle did not come back on a wide graph window"
    );
}

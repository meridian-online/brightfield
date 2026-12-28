//! **Click a part of a chart and see what it could become.** Bars of average
//! wind by weather: a click on the bars, the key or a search lists what they
//! could become, resting on one draws it, and a click or Enter keeps it.
//!
//! Each task here is done once with the pointer and once from the keyboard, on
//! the window a person has. What an outcome writes is held for every outcome in
//! `src/outcomes/tests.rs`; what is held here is that the section reaches it.

use crate::shelf_summary::{save_and_reopen, weather_bars};
use crate::support::scenes::Window;

use brightfield_shell::outcomes::Part;
use brightfield_shell::pipeline::PlotHandle;
use brightfield_spec::ast::{Component, Mark, PlotNode, Spec, ValueOrParamRef};
use brightfield_spec::edit::plot_at_path;
use brightfield_workbench::arrangement::INSPECTOR_RAIL;

fn hero(win: &Window) -> &PlotHandle {
    &win.app.chart_doc().composed.plots[0]
}

/// A window point from one in the hero's own box.
fn at(win: &Window, x: f64, y: f64) -> egui::Pos2 {
    win.app.composed_plot_rects()[0].min + egui::vec2(x as f32, y as f32)
}

/// A point on the middle bar, just above the axis.
fn on_a_bar(win: &Window) -> egui::Pos2 {
    let (tile, area) = (hero(win).rect, hero(win).data_area());
    at(
        win,
        area.x - tile.x + area.width / 2.0,
        area.y - tile.y + area.height - 14.0,
    )
}

/// The spec on the canvas now, a preview's included.
fn drawn_spec(win: &Window) -> Spec {
    let live = win.app.chart_doc().live_dashboard().expect("live");
    live.spec().clone()
}

fn marks_of(plot: &PlotNode) -> Vec<&Mark> {
    plot.items
        .iter()
        .filter_map(|item| match item {
            Component::Mark(m) => Some(m),
            _ => None,
        })
        .collect()
}

/// The drawn plot's marks and whether each has a sort.
fn marks(win: &Window) -> Vec<(String, bool)> {
    let spec = drawn_spec(win);
    let plot: &PlotNode = plot_at_path(&spec, &hero(win).path).expect("the plot");
    marks_of(plot)
        .iter()
        .map(|m| {
            (
                m.kind.wire_name().to_string(),
                m.options.contains_key("sort"),
            )
        })
        .collect()
}

/// The chart's bars as [`marks`] says them. A new chart draws its rows twice,
/// all of them and then the selected ones, and an outcome changes both.
fn bars(kind: &str, sorted: bool) -> [(String, bool); 2] {
    [(kind.to_string(), sorted), (kind.to_string(), sorted)]
}

fn part(win: &Window) -> Option<Part> {
    win.app.change_section().map(|c| c.part())
}

/// The middle of the drawn row for the outcome `id`.
fn row(win: &Window, id: &str) -> egui::Pos2 {
    let change = win.app.change_section().expect("the section is open");
    let rows = &change.drawn().rows;
    rows.iter()
        .find(|(held, _, _)| held == id)
        .unwrap_or_else(|| panic!("no row {id} in {rows:?}"))
        .2
        .center()
}

fn point(win: &mut Window, to: egui::Pos2) {
    win.run(vec![vec![egui::Event::PointerMoved(to)]]);
    win.settle();
}

/// Open the section from the keyboard and search for `words`.
fn search(win: &mut Window, words: &str) {
    win.press("shift-e");
    assert_eq!(part(win), Some(Part::Marks), "{}", win.said());
    win.type_text(words);
    win.settle();
}

#[test]
fn a_click_on_the_bars_previews_keeps_and_steps_back_a_sort() {
    let mut win = weather_bars("changesort");
    let was = drawn_spec(&win);
    let bar = on_a_bar(&win);
    win.click(bar);
    win.settle();
    assert_eq!(part(&win), Some(Part::Marks));
    assert_eq!(
        drawn_spec(&win),
        was,
        "opening the section changed the chart"
    );

    // Resting on it draws it; leaving puts the chart back. The shelf goes on
    // naming the mark.
    let biggest = row(&win, "sort-biggest");
    point(&mut win, biggest);
    assert_eq!(marks(&win), bars("barY", true));
    assert_eq!(
        win.app.chart_doc().shelf_preview(),
        Some((brightfield_workbench::channel::ShelfChannel::Mark, ""))
    );
    assert!(win.drawn.iter().all(|(_, text)| !text.contains("sort-")));
    point(&mut win, bar);
    assert_eq!(drawn_spec(&win), was);

    // A click keeps it, and the section stays for the next change.
    let biggest = row(&win, "sort-biggest");
    win.click(biggest);
    win.settle();
    point(&mut win, bar);
    assert_eq!(marks(&win), bars("barY", true));
    assert_eq!(part(&win), Some(Part::Marks));
    let change = win.app.change_section().unwrap();
    assert!(
        change.shown().all(|o| o.id != "sort-biggest"),
        "an outcome the chart already has is still offered"
    );

    win.press("escape");
    assert_eq!(part(&win), None);
    win.press("u");
    win.settle();
    assert_eq!(drawn_spec(&win), was, "one step back takes it off");
}

#[test]
fn the_keyboard_finds_previews_and_keeps_a_sort() {
    let mut win = weather_bars("changesortkey");
    let was = drawn_spec(&win);
    search(&mut win, "largest");
    win.key(egui::Key::ArrowDown);
    win.settle();
    let change = win.app.change_section().unwrap();
    assert_eq!(change.cursor(), Some("sort-biggest"));
    assert_eq!(marks(&win), bars("barY", true), "the arrow draws it");

    // Esc closes the section and drops what was only drawn.
    win.press("escape");
    assert_eq!(part(&win), None);
    assert_eq!(drawn_spec(&win), was);

    search(&mut win, "largest");
    win.press("enter");
    win.press("escape");
    assert_eq!(marks(&win), bars("barY", true), "Enter keeps it");
}

#[test]
fn bars_turn_on_their_side_and_the_file_says_so() {
    let mut win = weather_bars("changeturn");
    let bar = on_a_bar(&win);
    win.click(bar);
    win.settle();
    let turn = row(&win, "turn");
    win.click(turn);
    win.settle();
    win.press("escape");
    assert_eq!(marks(&win), bars("barX", false));
    let text = save_and_reopen(&mut win);
    assert!(text.contains("barX"), "{text}");
    assert_eq!(marks(&win), bars("barX", false));
}

#[test]
fn a_target_line_is_typed_previewed_kept_and_saved() {
    let mut win = weather_bars("changetarget");
    search(&mut win, "target line y");
    win.press("enter");
    let change = win.app.change_section().unwrap();
    assert!(change.drawn().field.is_some(), "a field for the number");

    win.type_text("3");
    win.settle();
    let lined = ["barY", "barY", "ruleY"];
    let drawn = |win: &Window| marks(win).into_iter().map(|(k, _)| k).collect::<Vec<_>>();
    assert_eq!(drawn(&win), lined, "drawn as it is typed");

    // Esc leaves the field, not the section.
    win.press("escape");
    assert_eq!(drawn(&win), ["barY", "barY"]);
    assert_eq!(part(&win), Some(Part::Marks));

    win.press("enter");
    win.type_text("three");
    win.press("enter");
    assert_eq!(drawn(&win), ["barY", "barY"], "words are not a number");
    let change = win.app.change_section().unwrap();
    assert!(
        change.drawn().field.is_some(),
        "the field stays to be mended"
    );
    win.press("escape");

    win.press("enter");
    win.type_text("3");
    win.press("enter");
    win.press("escape");
    assert_eq!(drawn(&win), lined);

    let text = save_and_reopen(&mut win);
    assert!(text.contains("ruleY"), "{text}");
    assert_eq!(drawn(&win), lined);
    let spec = drawn_spec(&win);
    let plot = plot_at_path(&spec, &hero(&win).path).unwrap();
    let marks = marks_of(plot);
    assert!(
        matches!(marks[2].options.get("y"), Some(ValueOrParamRef::Value(_))),
        "{:?}",
        marks[2].options
    );
}

#[test]
fn a_title_is_given_by_the_pointer_and_then_clicked() {
    let mut win = weather_bars("changetitle");
    win.press("shift-e");
    let chips = win.app.change_section().unwrap().drawn().parts.clone();
    let title = chips.iter().find(|(p, _)| *p == Part::Title).unwrap().1;
    win.click(title.center());
    win.settle();
    assert_eq!(part(&win), Some(Part::Title));
    let give = row(&win, "title");
    win.click(give);
    win.settle();
    win.type_text("Snow is calm");
    win.press("enter");
    win.press("escape");

    let drawn = hero(&win).title_box.expect("the chart drew its title");
    let middle = at(&win, drawn.center().x, drawn.center().y);
    win.click(middle);
    win.settle();
    assert_eq!(part(&win), Some(Part::Title), "a click on the title");
}

/// Tab goes round every part, and each lists something it could become or says
/// nothing matches; none of it is an edit.
#[test]
fn tab_steps_through_the_parts() {
    let mut win = weather_bars("changetab");
    let was = drawn_spec(&win);
    win.press("shift-e");
    let mut seen = Vec::new();
    for _ in Part::ALL {
        seen.push(part(&win).expect("open"));
        win.key(egui::Key::Tab);
        win.settle();
    }
    assert_eq!(seen, Part::ALL);
    assert_eq!(part(&win), Some(Part::Marks), "and round again");
    win.chord(egui::Modifiers::SHIFT, egui::Key::Tab);
    win.settle();
    assert_eq!(part(&win), Some(Part::Space));
    win.press("escape");
    assert_eq!(drawn_spec(&win), was);
}

/// A sweep across the plot is a selection and opens nothing, and the shelf's
/// own key still opens the shelf.
#[test]
fn a_sweep_opens_nothing_and_the_shelf_keeps_its_key() {
    let mut win = weather_bars("changesweep");
    let from = on_a_bar(&win);
    let to = from - egui::vec2(80.0, 60.0);
    win.run(vec![
        vec![egui::Event::PointerMoved(from)],
        vec![crate::support::harness::button(from, true)],
        vec![egui::Event::PointerMoved(to)],
        vec![crate::support::harness::button(to, false)],
        Vec::new(),
    ]);
    assert_eq!(part(&win), None);
    win.press("e");
    assert!(win.app.shelf_holds_keys());
    assert_eq!(part(&win), None);
}

/// The section draws a picture of the chart each way it could be.
#[test]
fn the_rows_in_view_are_given_pictures() {
    let mut win = weather_bars("changepictures");
    win.press("shift-e");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        win.settle();
        let change = win.app.change_section().unwrap();
        if change.pictures_ready() >= 3 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{} pictures",
            change.pictures_ready()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// A data file's page is a hero beside a column of tiles. A picture of a change
/// to the hero draws the hero alone, over the width it has.
#[test]
fn a_picture_of_a_data_files_page_is_of_its_hero() {
    let mut win = crate::support::scenes::data_file_of("changehero", "daily_weather.csv");
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::app::CHART,
    ));
    win.settle();
    let page = win.app.chart_doc().composed.plots.len();
    assert!(page > 1, "the page has tiles beside its hero");
    win.press("shift-e");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while win.app.change_section().unwrap().pictures_ready() == 0 {
        win.settle();
        assert!(std::time::Instant::now() < deadline, "no picture");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let change = win.app.change_section().unwrap();
    let picture = change
        .shown()
        .find_map(|o| change.picture_of(&o.id))
        .expect("a picture");
    let drawn: Vec<f64> = picture
        .plots
        .iter()
        .map(|p| p.rect.width)
        .filter(|w| *w > 0.0)
        .collect();
    assert_eq!((picture.plots.len(), drawn.len()), (page, 1));
    assert!(drawn[0] > 280.0, "the hero is {} wide", drawn[0]);
}

/// The rail stands as it did before the section opened it.
#[test]
fn closing_the_section_puts_the_rail_back() {
    let mut win = weather_bars("changeleave");
    let shut = win.app.rail_is_collapsed(INSPECTOR_RAIL);
    win.press("shift-e");
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));
    win.press("escape");
    assert_eq!(win.app.rail_is_collapsed(INSPECTOR_RAIL), shut);
    assert!(win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::app::CHART
    )));
}

/// Whether the section's search box has the keyboard.
fn searching(win: &Window) -> bool {
    let id = brightfield_shell::change_pane::search_id();
    win.ctx.memory(|m| m.has_focus(id))
}

/// Give the keys back to the chart with the section still open, as a click that
/// also selects a bar leaves them.
fn keys_to_the_chart(win: &mut Window) {
    let id = brightfield_shell::change_pane::search_id();
    win.ctx.memory_mut(|m| m.surrender_focus(id));
    win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::app::CHART,
    ));
    win.settle();
    assert!(!searching(win));
}

/// A number typed for a target line is let go when the reader turns to the
/// search, so Enter there answers the search.
#[test]
fn enter_in_the_search_does_not_keep_a_field_left_behind() {
    let mut win = weather_bars("changeleft");
    win.press("shift-e");
    let chips = win.app.change_section().unwrap().drawn().parts.clone();
    let y = chips.iter().find(|(p, _)| *p == Part::Y).unwrap().1;
    win.click(y.center());
    win.settle();
    let mut turns = 0;
    while win.app.change_section().unwrap().cursor() != Some("y-target") {
        win.key(egui::Key::ArrowDown);
        win.settle();
        turns += 1;
        assert!(turns < 60, "no target line on y");
    }
    win.press("enter");
    win.type_text("3");
    win.settle();
    assert_eq!(marks(&win).len(), 3, "the line is drawn as it is typed");

    let search = win.app.change_section().unwrap().drawn().search.unwrap();
    win.click(search.center());
    win.settle();
    assert_eq!(marks(&win), bars("barY", false), "the line goes");
    win.type_text("largest");
    win.settle();
    win.press("enter");
    win.press("escape");
    assert_eq!(marks(&win), bars("barY", true), "Enter keeps the sort");
}

/// The list is of the layer the shelf is on, and follows it.
#[test]
fn another_layer_lists_what_that_layer_could_become() {
    let mut win = weather_bars("changelayer");
    win.press("e");
    win.press("a");
    win.press("enter");
    while win.app.shelf_holds_keys() {
        win.press("escape");
    }
    crate::shelf_summary::put(&mut win, "m", "line");
    win.app.select_shelf_layer(0);
    win.settle();
    win.press("shift-e");
    win.settle();
    let offers = |win: &Window, id: &str| {
        let change = win.app.change_section().expect("open");
        let offered = change.shown().any(|o| o.id == id);
        offered
    };
    assert!(offers(&win, "sort-biggest"), "bars can be sorted");
    win.key(egui::Key::ArrowDown);
    win.settle();
    assert!(win.app.change_section().unwrap().cursor().is_some());

    win.app.select_shelf_layer(1);
    win.settle();
    assert!(!offers(&win, "sort-biggest"), "a line cannot");
    assert_eq!(win.app.change_section().unwrap().cursor(), None);

    win.app.select_shelf_layer(0);
    win.settle();
    assert!(offers(&win, "sort-biggest"));
}

/// Have the shelf's list for x draw another column, unkept.
fn preview_another_column(win: &mut Window, was: &Spec) {
    win.press("e");
    win.press("x");
    win.press("j");
    win.settle();
    if drawn_spec(win) == *was {
        win.press("k");
        win.press("k");
        win.settle();
    }
    assert_ne!(drawn_spec(win), *was, "the list draws another column");
}

/// A column the shelf's list was only drawing goes when the reader leaves the
/// chart, with the section open as without it.
#[test]
fn leaving_the_shelf_puts_its_column_back_with_the_section_open() {
    let mut win = weather_bars("changeshelf");
    let was = drawn_spec(&win);
    win.press("shift-e");
    keys_to_the_chart(&mut win);
    preview_another_column(&mut win, &was);
    assert!(part(&win).is_some(), "the section is still open");
    assert!(win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::protocol::OUTLINE,
    )));
    win.settle();
    win.settle();
    assert!(!win.app.shelf_holds_keys());
    assert_eq!(drawn_spec(&win), was);
}

/// The key that opens the section also gives an open one the keys, on the part
/// it was on.
#[test]
fn the_key_goes_to_a_section_already_open() {
    let mut win = weather_bars("changeagain");
    win.press("shift-e");
    win.key(egui::Key::Tab);
    win.settle();
    assert_eq!(part(&win), Some(Part::X));
    keys_to_the_chart(&mut win);
    win.press("shift-e");
    win.settle();
    assert!(searching(&win));
    assert_eq!(part(&win), Some(Part::X));
}

/// A preview stands only while the section that says what it is can be seen.
#[test]
fn a_section_out_of_view_draws_nothing_on_the_chart() {
    use brightfield_shell::inspector::Section;
    use brightfield_shell::window::RightRailTab;
    let mut win = weather_bars("changehidden");
    let was = drawn_spec(&win);
    let preview = |win: &mut Window| {
        win.key(egui::Key::ArrowDown);
        win.settle();
        assert_ne!(drawn_spec(win), was, "the arrow draws it");
    };
    win.press("shift-e");
    preview(&mut win);
    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.settle();
    assert_eq!(drawn_spec(&win), was, "under the Columns tab");

    keys_to_the_chart(&mut win);
    win.press("shift-e");
    win.settle();
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
    preview(&mut win);
    win.app.toggle_inspector_section(Section::Change);
    win.settle();
    assert_eq!(drawn_spec(&win), was, "closed at its header");
    assert!(part(&win).is_some(), "and still there to open again");
}

/// The section closes when the canvas leaves the chart, so nothing is done to
/// a chart out of sight, and the rail turns to what the canvas shows.
#[test]
fn leaving_the_chart_for_its_grid_closes_the_section() {
    use brightfield_shell::window::RightRailTab;
    let mut win = crate::support::scenes::data_file_of("changegrid", "daily_weather.csv");
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::app::CHART,
    ));
    win.settle();
    let was = drawn_spec(&win);
    win.press("shift-e");
    win.key(egui::Key::ArrowDown);
    win.settle();
    assert_ne!(drawn_spec(&win), was, "the arrow draws it");
    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    assert_eq!(part(&win), None);
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert_eq!(drawn_spec(&win), was);
}

/// Esc on the chart does not reach a section folded out of view.
#[test]
fn escape_leaves_a_section_out_of_view_as_it_is() {
    use brightfield_shell::inspector::Section;
    let mut win = weather_bars("changeesc");
    win.press("shift-e");
    win.app.toggle_inspector_section(Section::Change);
    win.settle();
    keys_to_the_chart(&mut win);
    win.press("escape");
    assert_eq!(part(&win), Some(Part::Marks));
    win.press("shift-e");
    win.settle();
    assert!(searching(&win));
    win.press("escape");
    assert_eq!(part(&win), None, "in view, it closes");
}

/// The command for the section, picked while the shelf has the keys, closes the
/// shelf's list and puts back the column it was drawing.
#[test]
fn turning_from_the_shelf_to_the_section_puts_its_column_back() {
    let mut win = weather_bars("changeturnto");
    let was = drawn_spec(&win);
    win.press("shift-e");
    keys_to_the_chart(&mut win);
    preview_another_column(&mut win, &was);
    win.app.open_queue().ask_verb("change-chart");
    win.settle();
    assert!(!win.app.shelf_holds_keys());
    assert_eq!(drawn_spec(&win), was);
    assert!(searching(&win));
}

/// Click the middle of the hero's legend, wherever the chart keeps it.
fn click_the_legend(win: &mut Window) {
    let to = legend_middle(win);
    win.click(to);
    win.settle();
}

fn legend_middle(win: &Window) -> egui::Pos2 {
    let handle = hero(win);
    let band = handle.legend_right.or(handle.legend_below);
    let band = band.expect("the chart keeps room for its legend");
    // A plot's rect and its legend's are on one page.
    let page = win.app.composed_plot_rects()[0].min
        - egui::vec2(handle.rect.x as f32, handle.rect.y as f32);
    page + egui::vec2(
        (band.x + band.width / 2.0) as f32,
        (band.y + band.height / 2.0) as f32,
    )
}

/// The legend answers a click at the plot's right and under it, where it is
/// drawn past the picture the plot is.
#[test]
fn a_legend_is_clicked_at_the_right_and_below() {
    let mut win = weather_bars("changelegend");
    crate::shelf_summary::put(&mut win, "c", "weather");
    assert!(hero(&win).legend_right.is_some(), "{}", win.said());
    click_the_legend(&mut win);
    assert_eq!(part(&win), Some(Part::Legend), "at the right");

    let below = row(&win, "legend-below");
    win.click(below);
    win.settle();
    win.press("escape");
    assert_eq!(part(&win), None);
    assert!(hero(&win).legend_below.is_some(), "{}", win.said());
    click_the_legend(&mut win);
    assert_eq!(part(&win), Some(Part::Legend), "below");
}

/// In a pane too short for its chart the legend under it is cut off, and a
/// click where it would have been is the console's.
#[test]
fn a_legend_cut_off_by_its_pane_takes_no_click() {
    let mut win = weather_bars("changelegendcut");
    crate::shelf_summary::put(&mut win, "c", "weather");
    click_the_legend(&mut win);
    let below = row(&win, "legend-below");
    win.click(below);
    win.settle();
    win.press("escape");
    win.open_console();
    let cut = |win: &Window| {
        let pane = win.app.chart_viewport().expect("a chart pane");
        let at = legend_middle(win);
        at.y > pane.bottom() + 1.0 && at.y < win.screen.bottom()
    };
    for height in (300..=800).rev().step_by(20) {
        let size = egui::vec2(win.screen.width(), height as f32);
        win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        win.settle();
        if cut(&win) {
            break;
        }
    }
    assert!(cut(&win), "no height cuts the legend off");
    let was = win.app.composed_plot_rects();
    click_the_legend(&mut win);
    assert_eq!(part(&win), None);
    assert_eq!(
        win.app.composed_plot_rects(),
        was,
        "the click moved nothing"
    );
}

/// Over a new chart not yet picked, and the front door, the key says nothing.
#[test]
fn the_key_is_silent_with_no_chart_on_the_canvas() {
    let quiet = |win: &mut Window, over: &str| {
        let was = win.said();
        win.press("shift-e");
        assert_eq!(part(win), None, "{over}");
        assert!(!win.answered.contains(&"change-chart"), "{over}");
        assert_eq!(win.app.menu_said(), None, "{over}");
        assert!(win.app.ribbon_reason().is_none(), "{over}");
        assert_eq!(win.said(), was, "{over}");
    };
    let mut win = Window::open(brightfield_shell::window::Boot::empty());
    quiet(&mut win, "the front door");
    let mut win = crate::support::scenes::data_file_of("changeunpicked", "daily_weather.csv");
    win.press("cmd-alt-n");
    assert!(win.app.four_square_cells().is_some(), "nothing to pick");
    quiet(&mut win, "a chart not picked");
}

/// A field closes when a step back gives its outcome a name the search does not
/// find, and what was typed in it comes off the chart.
#[test]
fn a_field_goes_when_the_search_no_longer_finds_its_row() {
    let mut win = weather_bars("changereword");
    search(&mut win, "give the chart a title");
    win.press("enter");
    win.type_text("Snow is calm");
    win.press("enter");
    let titled = drawn_spec(&win);
    win.press("escape");
    search(&mut win, "reword the title");
    // The two axes' titles are found by the same words.
    let mut turns = 0;
    while win.app.change_section().unwrap().cursor() != Some("title") {
        win.key(egui::Key::ArrowDown);
        win.settle();
        turns += 1;
        assert!(turns < 9, "the search does not find the title");
    }
    win.press("enter");
    win.settle();
    let field = |win: &Window| win.app.change_section().and_then(|c| c.drawn().field);
    assert!(field(&win).is_some(), "the title's field is open");
    win.type_text("Rain");
    win.settle();
    assert_ne!(drawn_spec(&win), titled, "it is drawn as it is typed");
    win.app
        .open_queue()
        .ask_verb(brightfield_shell::shelf::UNDO);
    win.settle();
    win.settle();
    assert!(hero(&win).title_box.is_none(), "the title is taken back");
    assert!(field(&win).is_none(), "and its field is closed");
    keys_to_the_chart(&mut win);
    win.press("shift-e");
    win.settle();
    assert!(searching(&win), "the key goes to the search");
}

/// Whether a frame has been asked for at once, since it was last read. A
/// blinking cursor or a watched file asks for one later, which is not counted.
fn woken(win: &Window) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let woken = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let wake = woken.clone();
    win.ctx.set_request_repaint_callback(move |asked| {
        if asked.delay.is_zero() {
            wake.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });
    woken
}

/// Draw frames as a window with no input does, only while one is asked for.
fn rest(win: &mut Window, woken: &std::sync::atomic::AtomicBool) {
    let began = std::time::Instant::now();
    while woken.swap(false, std::sync::atomic::Ordering::SeqCst) {
        win.run(vec![Vec::new()]);
        assert!(began.elapsed().as_secs() < 30, "the window never rests");
    }
}

/// Rest until every outcome in view that can have a picture has one.
fn rest_until_pictured(win: &mut Window, woken: &std::sync::atomic::AtomicBool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        // The worker asks for a frame as each picture lands.
        rest(win, woken);
        let change = win.app.change_section().expect("open");
        let pictured = change
            .drawn()
            .rows
            .iter()
            .filter(|(id, _, _)| change.outcome(id).is_some_and(|o| o.change().is_some()))
            .all(|(id, _, _)| change.picture_of(id).is_some());
        if pictured && change.unpictured().is_empty() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "rows left unpictured");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Rest the pointer on the section's list, where [`scroll_the_list`] turns the
/// wheel. Moving it takes the cursor, and scrolling under it does not.
fn point_at_the_list(win: &mut Window) {
    let over = win.app.change_section().unwrap().drawn().rows[0].2.center();
    point(win, over);
}

/// Turn the wheel under the pointer by `down` points.
fn scroll_the_list(win: &mut Window, down: f32) {
    win.run(vec![vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -down),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    }]]);
}

/// With no further event, a section that has just been opened, scrolled or
/// searched asks for the frames that picture its rows, and then for no more.
#[test]
fn an_idle_window_pictures_the_rows_and_comes_to_rest() {
    let mut win = weather_bars("changerest");
    win.press("shift-e");
    let woken = woken(&win);
    rest_until_pictured(&mut win, &woken);
    let first = win.app.change_section().unwrap().drawn().rows[0].0.clone();
    point_at_the_list(&mut win);
    scroll_the_list(&mut win, 300.0);
    rest_until_pictured(&mut win, &woken);
    let now = win.app.change_section().unwrap().drawn().rows[0].0.clone();
    assert_ne!(now, first, "the list scrolled");
    win.run(vec![vec![egui::Event::Text("grid".to_string())]]);
    rest_until_pictured(&mut win, &woken);
}

/// Turning to another part of the same chart and back keeps the pictures made.
#[test]
fn another_part_and_back_keeps_the_pictures() {
    let mut win = weather_bars("changeback");
    win.press("shift-e");
    let woken = woken(&win);
    rest_until_pictured(&mut win, &woken);
    let made = win.app.change_section().unwrap().pictures_ready();
    assert!(made > 0);
    win.key(egui::Key::Tab);
    win.run(vec![Vec::new()]);
    assert_eq!(part(&win), Some(Part::X));
    assert!(win.app.change_section().unwrap().pictures_ready() >= made);
}

/// Enter on a row that has been scrolled away brings it back with its field,
/// and the window comes to rest.
#[test]
fn a_field_opened_on_a_row_scrolled_away_is_brought_into_view() {
    let mut win = weather_bars("changeaway");
    win.press("shift-e");
    // The list for y is long enough to scroll its title away.
    win.key(egui::Key::Tab);
    win.key(egui::Key::Tab);
    win.settle();
    assert_eq!(part(&win), Some(Part::Y));
    point_at_the_list(&mut win);
    let mut turns = 0;
    while win.app.change_section().unwrap().cursor() != Some("y-title") {
        win.key(egui::Key::ArrowDown);
        win.settle();
        turns += 1;
        assert!(turns < 60, "no title to reword on y");
    }
    let woken = woken(&win);
    for down in [2000.0, -4000.0] {
        scroll_the_list(&mut win, down);
        rest_until_pictured(&mut win, &woken);
        let change = win.app.change_section().unwrap();
        let away = change.drawn().rows.iter().all(|(id, _, _)| id != "y-title");
        if away && change.cursor() == Some("y-title") {
            break;
        }
    }
    let change = win.app.change_section().unwrap();
    assert_eq!(change.cursor(), Some("y-title"));
    assert!(change.drawn().rows.iter().all(|(id, _, _)| id != "y-title"));
    win.run(vec![vec![crate::support::scenes::press(egui::Key::Enter)]]);
    rest_until_pictured(&mut win, &woken);
    let change = win.app.change_section().unwrap();
    assert!(change.drawn().field.is_some(), "the field is in view");
    let field = brightfield_shell::change_pane::field_id();
    assert!(win.ctx.memory(|m| m.has_focus(field)));
}

/// The section's own key brings an open field back into view with the keys, and
/// a click on another pane then takes them away.
#[test]
fn the_key_brings_back_a_field_scrolled_away() {
    let mut win = weather_bars("changebring");
    search(&mut win, "y");
    let mut turns = 0;
    while win.app.change_section().unwrap().cursor() != Some("y-title") {
        win.key(egui::Key::ArrowDown);
        win.settle();
        turns += 1;
        assert!(turns < 80, "no title to reword on y");
    }
    win.press("enter");
    assert!(win.app.change_section().unwrap().drawn().field.is_some());
    let over = win.app.change_section().unwrap().drawn().field.unwrap();
    point(&mut win, over.center());
    let woken = woken(&win);
    for down in [4000.0, -8000.0] {
        scroll_the_list(&mut win, down);
        rest_until_pictured(&mut win, &woken);
        if win.app.change_section().unwrap().drawn().field.is_none() {
            break;
        }
    }
    let change = win.app.change_section().unwrap();
    assert!(change.drawn().field.is_none(), "the field is scrolled away");
    let field = brightfield_shell::change_pane::field_id();
    win.ctx.memory_mut(|m| m.surrender_focus(field));
    win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::app::CHART,
    ));
    win.settle();
    win.press("shift-e");
    rest_until_pictured(&mut win, &woken);
    let change = win.app.change_section().unwrap();
    assert!(change.drawn().field.is_some(), "brought back");
    assert!(win.ctx.memory(|m| m.has_focus(field)));
    win.ctx.memory_mut(|m| m.surrender_focus(field));
    win.settle();
    let change = win.app.change_section().unwrap();
    assert!(!change.has_keys(&win.ctx), "the keys are not held on to");
}

/// A click on another row takes what was typed in an open field off the chart,
/// whether that row opens a field of its own or is kept.
#[test]
fn another_row_clicked_takes_off_what_was_typed() {
    let mut win = weather_bars("changeother");
    for asks in [true, false] {
        win.press("shift-e");
        win.key(egui::Key::Tab);
        win.key(egui::Key::Tab);
        win.settle();
        assert_eq!(part(&win), Some(Part::Y));
        let mut turns = 0;
        while win.app.change_section().unwrap().cursor() != Some("y-target") {
            win.key(egui::Key::ArrowDown);
            win.settle();
            turns += 1;
            assert!(turns < 60, "no target line on y");
        }
        win.press("enter");
        win.type_text("3");
        win.settle();
        assert_eq!(marks(&win).len(), 3, "the line is drawn as it is typed");

        let change = win.app.change_section().unwrap();
        let rows = &change.drawn().rows;
        let other = rows.iter().find(|(id, _, _)| {
            id != "y-target" && change.outcome(id).unwrap().ask().is_some() == asks
        });
        let to = other.expect("another row in view").2.center();
        win.click(to);
        win.settle();
        assert_eq!(marks(&win), bars("barY", false), "the line goes");
        let change = win.app.change_section().unwrap();
        assert_eq!(change.drawn().field.is_some(), asks);
        win.press("escape");
        win.press("escape");
        assert_eq!(part(&win), None);
    }
}

/// Enter on what the chart already says closes the field, and keeps nothing.
#[test]
fn a_value_the_chart_already_has_closes_its_field() {
    let mut win = weather_bars("changesame");
    for _ in 0..2 {
        search(&mut win, "heading name");
        win.press("enter");
        assert!(win.app.change_section().unwrap().drawn().field.is_some());
        win.type_text("Wind");
        win.press("enter");
        win.settle();
        assert!(win.app.change_section().unwrap().drawn().field.is_none());
        win.press("escape");
    }
    win.press("u");
    assert!(hero(&win).title_box.is_none(), "one title was kept");
}

/// On a chart that pans under a plain drag, a press that hardly moves is a click
/// and leaves the frame alone, one that travels pans and opens nothing, and one
/// that starts on the title does neither.
#[test]
fn a_press_on_a_chart_that_pans_is_a_click_or_a_pan() {
    let mut win = weather_bars("changepan");
    save_and_reopen(&mut win);
    let model = win.app.protocol_model();
    let charts = model.source().unwrap().dir.join("charts");
    let file = std::fs::read_dir(&charts)
        .unwrap()
        .map(|f| f.unwrap().path())
        .find(|f| f.extension().is_some_and(|e| e == "yaml"))
        .expect("the chart's file");
    let chart = std::fs::read_to_string(&file).unwrap();
    let mut chart: serde_yaml::Value = serde_yaml::from_str(&chart).unwrap();
    chart["title"] = "Wind".into();
    let items = chart["plot"].as_sequence_mut().unwrap();
    items.retain(|item| item.get("select").is_none());
    items.push(serde_yaml::from_str("{ select: panZoomY }").unwrap());
    std::fs::write(&file, serde_yaml::to_string(&chart).unwrap()).unwrap();
    let folder = charts.parent().unwrap().to_path_buf();
    win.open_path(&folder);
    win.settle();
    win.expand_spine();
    let name = file.file_stem().unwrap().to_string_lossy().to_string();
    let rows = win.app.spine_rows();
    let at_row = rows.iter().find(|r| r.label == name).unwrap().rect.center();
    win.click(at_row);
    win.settle();
    assert!(!hero(&win).pan_zoom.is_empty(), "{}", win.said());

    let ends = |win: &Window| {
        let y = hero(win)
            .scales
            .get(brightfield_render::channel::Channel::Y);
        let y = y.expect("y is drawn");
        (y.domain_min(), y.domain_max())
    };
    let sweep = |win: &mut Window, from: egui::Pos2, by: f32| {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let to = from + egui::vec2(0.0, by);
        win.run(vec![vec![egui::Event::PointerMoved(from)]]);
        win.run(vec![vec![button(from, true)]]);
        win.run(vec![vec![egui::Event::PointerMoved(to)]]);
        win.run(vec![vec![button(to, false)]]);
        win.settle();
    };
    let was = ends(&win);
    let title = hero(&win).title_box.expect("a title").center();
    let title = at(&win, title.x, title.y);
    sweep(&mut win, title, 40.0);
    assert_eq!((ends(&win), part(&win)), (was, None), "from the title");

    let bar = on_a_bar(&win);
    sweep(&mut win, bar, -40.0);
    assert_ne!(ends(&win), was, "a drag pans");
    assert_eq!(part(&win), None, "and opens nothing");

    let was = ends(&win);
    let bar = on_a_bar(&win);
    sweep(&mut win, bar, -2.0);
    assert_eq!(ends(&win), was, "a click with a tremble pans nothing");
    assert_eq!(part(&win), Some(Part::Marks));
}

/// Adding a literal target line (`ruleY`) to aggregated bars over more rows
/// than `MEASURED_INKED_MAX` leaves the session unsampled and prints no false
/// sampling note.
#[test]
fn target_line_over_large_aggregated_bars_stays_unsampled() {
    use brightfield_render::sample_policy::MEASURED_INKED_MAX;
    use brightfield_shell::pipeline::LiveDashboard;
    let rows = MEASURED_INKED_MAX + 5_000;
    let spec = format!(
        "\
data:
  big: \"SELECT CASE i % 4 WHEN 0 THEN 'a' WHEN 1 THEN 'b' WHEN 2 THEN 'c' ELSE 'd' END AS grp, (i % 10)::DOUBLE AS val FROM range({rows}) t(i)\"
plot:
  - mark: barY
    data: {{ from: big }}
    x: grp
    y: {{ avg: val }}
  - mark: ruleY
    data: {{ from: big }}
    y: 5
width: 640
height: 400
"
    );
    let mut live = LiveDashboard::load_str_unsampled(&spec, None)
        .expect("large aggregated bars + target line load")
        .sampled();
    assert_eq!(
        live.session()
            .drawn_primitive_estimate()
            .expect("primitive estimate"),
        0,
        "literal ruleY must not count table rows as row-level primitives"
    );
    assert!(
        live.session().sample().is_none(),
        "session must not turn on automatic sampling"
    );
    let composed = live.present().expect("chart composes");
    assert!(
        composed.plots[0].sample.is_none(),
        "plot must report no sampling notice: {:?}",
        composed.plots[0].sample
    );
}

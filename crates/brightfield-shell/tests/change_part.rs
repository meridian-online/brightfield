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
    let handle = hero(win);
    let band = handle.legend_right.or(handle.legend_below);
    let band = band.expect("the chart keeps room for its legend");
    // A plot's rect and its legend's are on one page.
    let page = win.app.composed_plot_rects()[0].min
        - egui::vec2(handle.rect.x as f32, handle.rect.y as f32);
    let to = page
        + egui::vec2(
            (band.x + band.width / 2.0) as f32,
            (band.y + band.height / 2.0) as f32,
        );
    win.click(to);
    win.settle();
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

/// With no further event, a section that has just been scrolled or searched
/// asks for the frames that picture its rows, and then for no more.
#[test]
fn an_idle_window_pictures_the_rows_and_comes_to_rest() {
    let mut win = weather_bars("changerest");
    win.press("shift-e");
    let woken = woken(&win);
    // Draw frames as a window with no input does, only while one is asked for.
    let rest = |win: &mut Window| {
        let began = std::time::Instant::now();
        while woken.swap(false, std::sync::atomic::Ordering::SeqCst) {
            win.run(vec![Vec::new()]);
            assert!(began.elapsed().as_secs() < 30, "the window never rests");
        }
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let pictured = |win: &Window| {
        let change = win.app.change_section().expect("open");
        change.unpictured().is_empty()
            && change
                .drawn()
                .rows
                .iter()
                .filter(|(id, _, _)| change.outcome(id).is_some_and(|o| o.change().is_some()))
                .all(|(id, _, _)| change.picture_of(id).is_some())
    };
    // The worker asks for a frame as each picture lands.
    let wait = |win: &mut Window| loop {
        rest(win);
        if pictured(win) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "rows left unpictured");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    wait(&mut win);
    win.run(vec![vec![egui::Event::Text("grid".to_string())]]);
    wait(&mut win);
}

/// A click beside a bar is one on the empty space, as it is for the chart's
/// own selection, which such a click clears.
#[test]
fn a_click_above_a_short_bar_is_on_the_space() {
    let mut win = weather_bars("changebeside");
    let (tile, area) = (hero(&win).rect, hero(&win).data_area());
    let found: Vec<Option<Part>> = [0.1, 0.3, 0.5, 0.7, 0.9]
        .into_iter()
        .map(|across| {
            let above = at(
                &win,
                area.x - tile.x + area.width * across,
                area.y - tile.y + 3.0,
            );
            win.click(above);
            win.settle();
            part(&win)
        })
        .collect();
    assert!(found.contains(&Some(Part::Space)), "{found:?}");
    let bar = on_a_bar(&win);
    win.click(bar);
    win.settle();
    assert_eq!(part(&win), Some(Part::Marks));
}

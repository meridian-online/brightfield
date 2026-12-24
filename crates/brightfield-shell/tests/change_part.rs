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

    // Resting on it draws it; leaving puts the chart back.
    let biggest = row(&win, "sort-biggest");
    point(&mut win, biggest);
    assert_eq!(marks(&win), bars("barY", true));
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

/// Opening the section over a million rows holds no frame: what the part could
/// become is read off the spec and the profile already held, and the pictures
/// are drawn on another thread. Its times are printed for the pull request.
#[test]
#[ignore = "a measure over a million rows, run by hand in a release build"]
fn opening_the_section_over_a_million_rows_holds_no_frame() {
    use brightfield_shell::window::Boot;
    use std::time::Instant;

    let dir = std::env::temp_dir().join(format!("bf-change-million-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let rows = dir.join("million.csv");
    let mut text = String::from("region,price,size\n");
    for i in 0..1_000_000_u32 {
        use std::fmt::Write;
        writeln!(text, "r{},{}.{},{}", i % 12, i % 997, i % 10, i % 613).unwrap();
    }
    std::fs::write(&rows, text).expect("the rows");
    let boot = Boot::data_file(rows.to_str().unwrap()).expect("the file opens");
    let mut win = Window::open(boot);
    win.applied.clear();
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::app::CHART,
    ));
    win.settle();

    // Each frame is timed by itself, so a slow one cannot hide among others.
    let shift_e = crate::support::scenes::chord(egui::Modifiers::SHIFT, egui::Key::E);
    let began = Instant::now();
    win.run(vec![vec![shift_e]]);
    let opened = began.elapsed();
    let mut longest = opened;
    let mut frame = |win: &mut Window| {
        let began = Instant::now();
        win.run(vec![Vec::new()]);
        longest = longest.max(began.elapsed());
    };
    frame(&mut win);
    assert!(part(&win).is_some(), "{}", win.said());

    let want = win.app.change_section().unwrap().drawn().rows.len().min(3);
    assert!(want > 0, "the section lists nothing");
    while win.app.change_section().unwrap().pictures_ready() < want {
        frame(&mut win);
        assert!(began.elapsed().as_secs() < 60, "no pictures in a minute");
    }
    println!(
        "opening frame {opened:?}; {want} pictures after {:?}; longest frame {longest:?}",
        began.elapsed()
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(longest.as_millis() < 100, "a frame took {longest:?}");
}

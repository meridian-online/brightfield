//! **Starting a chart from plain words and from a longer list of pictures**:
//! the two tasks of counting rows by group and of comparing several columns,
//! each from an empty chart by the pointer and by the keyboard alone, and the
//! words box, `More charts` and the marks they go through.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use brightfield_shell::four_square::{words_id, Cell, FourSquare, FEWER_CHARTS, MORE_CHARTS};
use brightfield_shell::window::Boot;
use brightfield_spec::ast::{Component, Mark, MarkData};
use brightfield_spec::edit::plot_at_path;

use crate::support::scenes::{self, Window};

/// A shop's orders: a category to group by, a date and a measure.
fn orders_csv() -> String {
    let mut out = String::from("ordered,region,amount\n");
    for i in 0..60 {
        let region = ["north", "south", "east", "west"][i % 4];
        out.push_str(&format!(
            "2026-01-{:02},{region},{}\n",
            i % 20 + 1,
            i * 7 % 50
        ));
    }
    out
}

/// One column for each product, and one row to a day.
fn products_csv() -> String {
    let mut out = String::from("day,tea,coffee,cocoa\n");
    for i in 1..=20 {
        out.push_str(&format!(
            "2026-01-{i:02},{},{},{}\n",
            i * 2,
            50 - i,
            i % 7 + 10
        ));
    }
    out
}

/// `csv` saved as a Protocol, with an empty chart open over its table.
fn new_chart_over(stem: &str, csv: &str) -> (Window, PathBuf) {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let nth = OPENED.fetch_add(1, Ordering::Relaxed);
    let dir = scenes::scratch().join(format!("start-{stem}-{}-{nth}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    let file = dir.join(format!("{stem}.csv"));
    std::fs::write(&file, csv).expect("the rows");
    let boot = Boot::data_file(file.to_str().expect("utf-8")).expect("the file opens");
    let mut win = Window::open(boot);
    win.press("cmd-s");
    win.settle();
    assert!(dir.join("arcform.yaml").is_file(), "{}", win.said());
    win.press("cmd-alt-n");
    win.settle();
    assert!(win.app.start_list().is_some(), "no list: {}", win.said());
    (win, dir)
}

fn listed(win: &Window) -> &FourSquare {
    win.app.start_list().expect("the list shows")
}

/// Let the pictures in view land.
fn wait_for_pictures(win: &mut Window) {
    let until = Instant::now() + Duration::from_secs(60);
    win.settle();
    while win.app.four_square_pending() {
        assert!(Instant::now() < until, "the pictures did not land");
        std::thread::sleep(Duration::from_millis(5));
        win.settle();
    }
}

/// The first entry `wanted` holds for, by its place in the list.
fn entry(win: &Window, wanted: impl Fn(&Cell) -> bool) -> usize {
    listed(win)
        .cells()
        .position(wanted)
        .unwrap_or_else(|| panic!("not listed: {:?}", listed(win).cells().collect::<Vec<_>>()))
}

fn click_entry(win: &mut Window, index: usize) {
    let at = win.app.four_square_cell_rect(index).expect("it is in view");
    win.click(at.center());
}

/// The marks of the chart on the canvas.
fn marks(win: &Window) -> Vec<Mark> {
    let doc = win.app.chart_doc();
    let spec = doc.live_dashboard().expect("a chart").spec();
    let plot = plot_at_path(spec, &doc.composed.plots[0].path).expect("a plot");
    plot.items
        .iter()
        .filter_map(|item| match item {
            Component::Mark(mark) => Some(mark.clone()),
            _ => None,
        })
        .collect()
}

fn reads(mark: &Mark) -> &str {
    match &mark.data {
        Some(MarkData::From { source, .. }) => source,
        _ => "",
    }
}

/// The chart counts the rows in each region.
fn counts_by_region(win: &Window) {
    assert!(
        win.app.start_list().is_none(),
        "nothing was picked: {}",
        win.said()
    );
    let marks = marks(win);
    let options = format!("{:?}", marks[0].options);
    assert_eq!(marks[0].kind.wire_name(), "barX", "{options}");
    assert!(
        options.contains("region") && options.contains("Count"),
        "{options}"
    );
}

/// The chart draws a line for each product from the step it added, which the
/// Protocol does not hold until it is saved.
fn compares_products(win: &mut Window, dir: &std::path::Path) {
    assert!(
        win.app.start_list().is_none(),
        "nothing was picked: {}",
        win.said()
    );
    let drawn = marks(win);
    assert_eq!(drawn[0].kind.wire_name(), "lineY");
    assert_eq!(reads(&drawn[0]), "products_unpivoted", "{}", win.said());
    assert!(drawn[0].options.contains_key("stroke"));
    let manifest = || std::fs::read_to_string(dir.join("arcform.yaml")).expect("a manifest");
    assert!(
        !manifest().contains("products_unpivoted"),
        "written before Save"
    );
    win.press("cmd-s");
    win.settle();
    assert!(manifest().contains("products_unpivoted"), "{}", win.said());
}

#[test]
fn rows_are_counted_by_group_with_the_pointer() {
    let (mut win, _) = new_chart_over("orders", &orders_csv());
    let words = listed(&win).words_drawn().expect("the words box");
    win.click(words.center());
    win.type_text("how many in each region");
    win.settle();
    let first = listed(&win).shown()[0];
    click_entry(&mut win, first);
    counts_by_region(&win);
}

#[test]
fn rows_are_counted_by_group_with_the_keyboard() {
    let (mut win, _) = new_chart_over("orders", &orders_csv());
    win.key(egui::Key::ArrowUp);
    assert!(win.ctx.memory(|m| m.has_focus(words_id())), "no words box");
    win.type_text("how many in each region");
    win.key(egui::Key::Enter);
    win.settle();
    counts_by_region(&win);
}

#[test]
fn columns_are_compared_with_the_pointer() {
    let (mut win, dir) = new_chart_over("products", &products_csv());
    let more = listed(&win).more_drawn().expect("the button");
    assert!(win.drawn.iter().any(|(_, text)| text == MORE_CHARTS));
    win.click(more.center());
    assert!(win.drawn.iter().any(|(_, text)| text == FEWER_CHARTS));
    let lines = entry(&win, |c| matches!(c, Cell::Step { .. }));
    // The entry after the first four, brought into view as a wheel does.
    let at = win.app.four_square_cell_rect(0).expect("a cell").center();
    win.run(vec![vec![egui::Event::PointerMoved(at)]]);
    for _ in 0..40 {
        if win
            .app
            .four_square_cell_rect(lines)
            .is_some_and(|r| r.height() > 100.0)
        {
            break;
        }
        win.run(vec![vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -60.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::default(),
        }]]);
        win.settle();
    }
    assert!(
        win.drawn
            .iter()
            .any(|(_, text)| text == "Adds a step: unpivot columns"),
        "the picture does not say which step it needs"
    );
    wait_for_pictures(&mut win);
    let picture = listed(&win).picture(lines).expect("it has a picture");
    assert_eq!(picture.plots.len(), 1);
    click_entry(&mut win, lines);
    compares_products(&mut win, &dir);
}

#[test]
fn columns_are_compared_with_the_keyboard() {
    let (mut win, dir) = new_chart_over("products", &products_csv());
    let lines = |win: &Window| entry(win, |c| matches!(c, Cell::Step { .. }));
    // Down from the last row of the four shows the rest of the list.
    win.key(egui::Key::ArrowDown);
    assert!(!listed(&win).scrolls());
    win.key(egui::Key::ArrowDown);
    assert!(listed(&win).scrolls(), "the rest of the list does not show");
    assert_eq!(listed(&win).cursor(), lines(&win));
    win.key(egui::Key::Enter);
    win.settle();
    compares_products(&mut win, &dir);
}

/// The five commonest of thousands of values, and the rest as one bar.
#[test]
fn a_very_wide_category_starts_from_its_top_five() {
    let mut csv = String::from("product\n");
    for i in 0..3000 {
        // The first five are counted more often than the others' twice.
        let times = if i < 5 { 12 - i } else { 2 };
        csv.push_str(&format!("item {i}\n").repeat(times));
    }
    let (mut win, _) = new_chart_over("wide", &csv);
    win.key(egui::Key::ArrowUp);
    win.type_text("top five product");
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(reads(&marks(&win)[0]), "wide_top_five", "{}", win.said());
    let bars = &win.app.chart_doc().composed.plots[0].scales;
    let drawn = format!("{bars:?}");
    for name in ["item 0", "item 4", "Other"] {
        assert!(drawn.contains(name), "{name} is not drawn: {drawn}");
    }
    assert!(!drawn.contains("item 5"), "a sixth value is drawn: {drawn}");
}

/// A Run or a Save straight after a pick records the step, though the chart's
/// page is still loading on the worker.
#[test]
fn a_step_still_loading_is_recorded() {
    let (mut win, _) = new_chart_over("products", &products_csv());
    win.app.set_loading_shelf_pages_on_a_worker(true);
    let step = {
        win.key(egui::Key::ArrowDown);
        win.key(egui::Key::ArrowDown);
        entry(&win, |c| matches!(c, Cell::Step { .. }))
    };
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, step));
    assert!(
        win.app.chart_doc().waiting_steps().is_empty(),
        "it landed at once, so this holds nothing"
    );
    let recorded = win.app.record_pending().expect("it records");
    assert_eq!(recorded, ["products_unpivoted"]);
}

/// The four-square's own reasons do not hold back the mark words find.
#[test]
fn a_place_no_chart_fills_does_not_come_before_a_mark_that_draws() {
    let mut csv = String::from("at,amount\n");
    for i in 0..40 {
        csv.push_str(&format!("2026-01-01 10:{i:02}:00,{}.5\n", i * 7 % 50));
    }
    let (mut win, _) = new_chart_over("moments", &csv);
    assert!(listed(&win)
        .cells()
        .any(|c| matches!(c, Cell::Reason { line } if line.contains("dots"))));
    win.key(egui::Key::ArrowUp);
    win.type_text("dots");
    let first = listed(&win).shown()[0];
    let first = listed(&win).cells().nth(first);
    assert!(
        matches!(first, Some(Cell::Mark { on: Ok(_), .. })),
        "{first:?}"
    );
    win.key(egui::Key::Enter);
    win.settle();
    assert!(win.app.start_list().is_none(), "nothing was picked");
}

/// The four-square's own reasons come after the charts words find.
#[test]
fn a_place_no_chart_fills_is_not_what_enter_picks() {
    let mut csv = String::from("region\n");
    for i in 0..40 {
        csv.push_str(["north\n", "south\n", "east\n"][i % 3]);
    }
    let (mut win, _) = new_chart_over("places", &csv);
    assert!(listed(&win)
        .cells()
        .any(|c| matches!(c, Cell::Reason { .. })));
    win.key(egui::Key::ArrowUp);
    win.type_text("count");
    win.key(egui::Key::Enter);
    win.settle();
    assert!(win.app.start_list().is_none(), "nothing was picked");
}

/// The chart and the step it needed are one move, over a chart nobody asked to
/// see: one Step back takes back all of it.
#[test]
fn one_step_back_takes_back_a_chart_and_the_step_it_started_with() {
    let (mut win, dir) = new_chart_over("products", &products_csv());
    let manifest = std::fs::read(dir.join("arcform.yaml")).expect("a manifest");
    win.key(egui::Key::ArrowUp);
    win.type_text("compare tea and coffee");
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(
        reads(&marks(&win)[0]),
        "products_unpivoted",
        "{}",
        win.said()
    );
    win.press("cmd-alt-z");
    win.settle();
    assert!(win.app.draft().is_none(), "the draft stays: {}", win.said());
    assert!(win.app.chart_doc().waiting_steps().is_empty());
    assert_eq!(
        std::fs::read(dir.join("arcform.yaml")).expect("a manifest"),
        manifest
    );
}

/// A later change over a chart that started with a step is a move of its own.
#[test]
fn a_later_change_steps_back_alone() {
    let (mut win, _) = new_chart_over("products", &products_csv());
    win.key(egui::Key::ArrowUp);
    win.type_text("compare tea and coffee");
    win.key(egui::Key::Enter);
    win.settle();
    win.app.open_queue().ask_verb("change-chart");
    win.settle();
    win.type_text("areaY");
    win.key(egui::Key::Enter);
    win.settle();
    win.key(egui::Key::Escape);
    assert_eq!(marks(&win)[0].kind.wire_name(), "areaY", "{}", win.said());
    win.press("cmd-alt-z");
    win.settle();
    assert!(win.app.draft().is_some(), "the draft went too");
    assert_eq!(marks(&win)[0].kind.wire_name(), "lineY");
    assert_eq!(reads(&marks(&win)[0]), "products_unpivoted");
}

/// The list ends with the marks. One that can be drawn starts a chart of it,
/// and one that cannot says why and picks nothing.
#[test]
fn a_mark_is_found_by_its_name_and_a_greyed_one_says_why() {
    let (mut win, _) = new_chart_over("orders", &orders_csv());
    win.key(egui::Key::ArrowUp);
    win.type_text("waffleY");
    win.settle();
    let waffle = listed(&win).shown()[0];
    let refused = listed(&win)
        .cell(waffle)
        .and_then(Cell::refused)
        .map(str::to_string);
    let refused = refused.expect("a waffle cannot be set up here");
    assert!(
        win.drawn.iter().any(|(_, text)| text.contains(&refused)),
        "the reason {refused:?} is not drawn"
    );
    let toasts = win.app.toasts().len();
    click_entry(&mut win, waffle);
    assert!(win.app.start_list().is_some(), "a greyed mark was picked");
    assert!(
        win.app.toasts().len() > toasts,
        "the click does not say why"
    );

    let words = listed(&win).words_drawn().expect("the words box");
    win.click(words.center());
    win.key(egui::Key::Escape);
    win.click(words.center());
    win.type_text("areaY");
    win.key(egui::Key::Enter);
    win.settle();
    assert!(
        win.app.start_list().is_none(),
        "nothing was picked: {}",
        win.said()
    );
    assert_eq!(marks(&win)[0].kind.wire_name(), "areaY");
    win.press("cmd-alt-z");
    win.settle();
    assert!(win.app.draft().is_none(), "one Step back leaves the draft");
}

/// The words box holds every key typed in it: none reaches the shelf, whose
/// bare letters open its lists, and Esc goes back a step at a time.
#[test]
fn the_words_box_keeps_its_letters_and_esc_goes_back() {
    let (mut win, _) = new_chart_over("orders", &orders_csv());
    win.key(egui::Key::ArrowUp);
    // A press as the platform sends one: the key and the letter it types. The
    // bare e gives the shelf the keys, and x then opens its list of columns.
    let shelf_keys = [
        (egui::Key::E, "e"),
        (egui::Key::X, "x"),
        (egui::Key::C, "c"),
    ];
    let typed = |win: &mut Window| {
        for (key, letter) in shelf_keys {
            win.run(vec![
                vec![scenes::press(key), egui::Event::Text(letter.into())],
                Vec::new(),
            ]);
        }
    };
    typed(&mut win);
    assert!(!win.app.shelf_holds_keys(), "the shelf took the keys");
    assert!(
        win.app.protocol_model().column_list().is_none(),
        "a shelf list opened"
    );
    assert!(win.drawn.iter().any(|(_, text)| text == "exc"), "not typed");
    assert!(win
        .drawn
        .iter()
        .any(|(_, text)| text.starts_with("Nothing matches")));
    // Enter on nothing found picks nothing.
    win.key(egui::Key::Enter);
    assert!(win.app.start_list().is_some());
    win.key(egui::Key::ArrowUp);
    win.key(egui::Key::Escape);
    assert_eq!(listed(&win).shown(), [0, 1, 2, 3], "the words stay");
    win.key(egui::Key::Escape);
    assert!(
        !win.ctx.memory(|m| m.has_focus(words_id())),
        "the box keeps the keys"
    );
    assert!(win.app.start_list().is_some());
    // The same keys out of the box do reach the shelf.
    typed(&mut win);
    assert!(win.app.shelf_holds_keys() || win.app.protocol_model().column_list().is_some());
}

/// Asking for more charts over words that found nothing shows the whole list.
#[test]
fn more_charts_clears_the_words() {
    let (mut win, _) = new_chart_over("orders", &orders_csv());
    win.key(egui::Key::ArrowUp);
    win.type_text("zzz");
    win.settle();
    assert!(listed(&win).shown().is_empty());
    let more = listed(&win).more_drawn().expect("the button");
    win.click(more.center());
    let all = listed(&win).cells().count();
    assert!(all > 4);
    assert_eq!(listed(&win).shown().len(), all);
}

/// Turn the wheel over the list until its first cells are out of view.
fn wheel_away(win: &mut Window, over: egui::Pos2) {
    win.run(vec![vec![egui::Event::PointerMoved(over)]]);
    for _ in 0..8 {
        win.run(vec![vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::default(),
        }]]);
        win.settle();
    }
    for _ in 0..20 {
        win.settle();
    }
}

/// Enter over an entry out of view goes back to it, and the next picks it.
fn enter_goes_back_first(win: &mut Window) {
    let cursor = listed(win).cursor();
    assert!(
        win.app.four_square_cell_rect(cursor).is_none(),
        "still in view"
    );
    win.key(egui::Key::Enter);
    win.settle();
    assert!(win.app.start_list().is_some(), "picked out of view");
    assert!(
        win.app.four_square_cell_rect(cursor).is_some(),
        "not brought back"
    );
    win.key(egui::Key::Enter);
    win.settle();
    assert!(win.app.start_list().is_none(), "Enter does not pick it");
}

/// Enter over a list the wheel has moved picks nothing nobody can see.
#[test]
fn enter_goes_back_to_an_entry_scrolled_out_of_view() {
    let (mut win, _) = new_chart_over("orders", &orders_csv());
    let more = listed(&win).more_drawn().expect("the button");
    let at = win.app.four_square_cell_rect(0).expect("a cell").center();
    win.click(more.center());
    wheel_away(&mut win, at);
    enter_goes_back_first(&mut win);
}

/// The same from the words box, which keeps the keys while the wheel turns.
#[test]
fn enter_in_the_words_box_goes_back_to_the_first_found() {
    let (mut win, _) = new_chart_over("orders", &orders_csv());
    let at = win.app.four_square_cell_rect(0).expect("a cell").center();
    win.key(egui::Key::ArrowUp);
    win.type_text("amount");
    win.settle();
    wheel_away(&mut win, at);
    assert!(win.ctx.memory(|m| m.has_focus(words_id())), "no words box");
    enter_goes_back_first(&mut win);
}

/// The list follows the Protocol: a step's picture is greyed while the folder
/// cannot be written and live once it can.
#[cfg(unix)]
#[test]
fn a_step_is_greyed_while_the_protocol_is_read_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let (mut win, dir) = new_chart_over("products", &products_csv());
    win.key(egui::Key::ArrowDown);
    win.key(egui::Key::ArrowDown);
    let step = entry(&win, |c| matches!(c, Cell::Step { .. }));
    let refused = |win: &Window| {
        listed(win)
            .cell(step)
            .and_then(Cell::refused)
            .map(str::to_string)
    };
    assert_eq!(refused(&win), None);
    let manifest = dir.join("arcform.yaml");
    let set = |mode| {
        for path in [&manifest, &dir] {
            let bits = if path.is_dir() { mode | 0o111 } else { mode };
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).expect("mode");
        }
    };
    set(0o444);
    win.settle();
    let while_read_only = refused(&win);
    set(0o644);
    assert!(while_read_only.is_some(), "live over a read-only Protocol");
    win.settle();
    assert_eq!(refused(&win), None, "greyed over a writable Protocol");
    win.key(egui::Key::Enter);
    win.settle();
    compares_products(&mut win, &dir);
}

/// Taking the starting change back from the shelf, with a move over the grid
/// made since, leaves later changes as moves of their own.
#[test]
fn a_change_made_after_the_first_was_undone_steps_back_alone() {
    let (mut win, _) = new_chart_over("orders", &orders_csv());
    win.key(egui::Key::ArrowUp);
    win.type_text("areaY");
    win.key(egui::Key::Enter);
    win.settle();
    assert!(win.app.draft().is_some_and(|d| d.started_changed));
    let moves = win.app.chart_doc().exploratory_moves().len();
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            order: Some("amount desc".to_string()),
            ..Default::default()
        });
    win.settle();
    assert_eq!(
        win.app.chart_doc().exploratory_moves().len(),
        moves + 1,
        "the sort is no move"
    );
    win.key(egui::Key::E);
    win.key(egui::Key::U);
    win.settle();
    let started_from = marks(&win)[0].kind;
    assert_ne!(started_from.wire_name(), "areaY", "not undone");
    // The sort goes, and the draft's pick is the last move again.
    win.press("cmd-alt-z");
    win.settle();
    win.key(egui::Key::Escape);
    win.app.open_queue().ask_verb("change-chart");
    win.settle();
    win.type_text("areaY");
    win.key(egui::Key::Enter);
    win.settle();
    win.key(egui::Key::Escape);
    assert_eq!(marks(&win)[0].kind.wire_name(), "areaY", "{}", win.said());
    win.press("cmd-alt-z");
    win.settle();
    assert!(win.app.draft().is_some(), "the draft went too");
    assert_eq!(marks(&win)[0].kind, started_from);
}

/// The words box gives up the keys when the list leaves the canvas.
#[test]
fn leaving_the_list_gives_the_keys_back() {
    let (mut win, _) = new_chart_over("orders", &orders_csv());
    win.key(egui::Key::ArrowUp);
    assert!(win.ctx.memory(|m| m.has_focus(words_id())));
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 0));
    win.settle();
    assert!(win.app.start_list().is_none());
    assert!(
        !win.ctx.egui_wants_keyboard_input(),
        "the box keeps the keys"
    );
}

/// A picture is drawn when its cell comes into view, and not before.
#[test]
fn a_picture_is_drawn_as_it_comes_into_view() {
    let (mut win, _) = new_chart_over("orders", &orders_csv());
    wait_for_pictures(&mut win);
    let at_rest = win.app.four_square_pictures_ready();
    assert!(at_rest <= 4);
    let more = listed(&win).more_drawn().expect("the button");
    win.click(more.center());
    wait_for_pictures(&mut win);
    let charts = listed(&win)
        .cells()
        .filter(|c| c.preview_spec().is_some())
        .count();
    assert!(
        win.app.four_square_pictures_ready() < charts,
        "all {charts} were drawn"
    );
    // Down the list, the cursor's own cell is brought into view and drawn.
    for _ in 0..3 {
        win.key(egui::Key::ArrowDown);
    }
    win.settle();
    wait_for_pictures(&mut win);
    let cursor = listed(&win).cursor();
    assert!(
        win.app.four_square_cell_rect(cursor).is_some(),
        "the cursor is out of view"
    );
    assert!(
        listed(&win).picture(cursor).is_some(),
        "no picture at the cursor"
    );
    assert!(win.app.four_square_pictures_ready() > at_rest);
}

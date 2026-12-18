//! `summarise-rows` in the window: the rows grouped by a column and counted at
//! once, then shaped in the form the inspector's Operation section draws.
//! `shift-f` on a cell, or "Count each value" at the head of a header's menu,
//! begins a count of each of the column's values; *+ group* and *+ value* add
//! to it, each edit previews arc's model, and Enter keeps the step.
//!
//! Each window is over a copy of a fixture in a folder of the test's own, and
//! arc is the `brightfield-shell` binary cargo built for the suite.

use crate::support::operations;

use brightfield_shell::operation_ui::header::COUNT_EACH_VALUE;
use brightfield_shell::operation_ui::summarise_rows::{AGGREGATES_FIELD, GROUP_BY_FIELD};
use brightfield_shell::window::KEEPING_ONCE_READ;
use operations::OpWindow;

const SAMPLE: &str = "california_housing_sample.csv";

/// A table of 47 columns, wider than a menu of its values is tall.
const WIDE: &str = "epoch-ai-models-synthetic.csv";

/// The rows of the housing sample.
const SAMPLE_ROWS: u64 = 240;

/// Run `start` until arc's description has come and it begins a draft.
fn until_making(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.making().is_some() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.key(egui::Key::Escape);
    }
    panic!("the draft never began: {:?}", win.said());
}

/// Begin the summary with `shift-f` on `column`'s cell, and wait for its
/// preview.
fn summarise_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_making(win, |win| win.press("shift-f"));
    answered(win);
}

/// Wait for the draft's answer and the preview it gives.
fn answered(win: &mut OpWindow) {
    win.settle_reads();
    win.wait_for_preview();
}

/// Click the text drawn as exactly `text`.
fn click_exact(win: &mut OpWindow, text: &str) {
    let at = win
        .text_rects
        .iter()
        .find(|(drawn, _)| drawn == text)
        .unwrap_or_else(|| panic!("no text {text:?} was drawn: {:?}", win.texts))
        .1
        .center();
    win.click(at);
}

/// Replace the text of the form's field `id` with `text`.
fn retype(win: &mut OpWindow, id: &str, text: &str) {
    let rect = win
        .ctx
        .read_response(egui::Id::new(id))
        .unwrap_or_else(|| panic!("the form drew no field {id}"))
        .rect;
    win.click(rect.center());
    win.key_with(egui::Key::A, egui::Modifiers::COMMAND);
    win.type_text(text);
    answered(win);
}

/// The sum of the preview's column `column` over the page it holds.
fn sum_of(win: &OpWindow, column: &str) -> u64 {
    (0..)
        .map_while(|row| win.grid_cell(row, column))
        .map(|cell| cell.replace(',', "").parse::<u64>().expect("a count"))
        .sum()
}

#[test]
fn summarise_rows_starts_from_a_cell_as_a_count_of_each_value() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    summarise_with_key(&mut win, "house_age");
    let draft = win.making().expect("the summary is being made");
    assert_eq!(draft.long_name, "summarise-rows");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("group_by"), Some("house_age"));
    assert_eq!(draft.value("aggregates"), Some("count(*) AS n"));
    // The form is in the Operation section, under the operation's name.
    assert!(
        win.texts.iter().any(|t| t == "Summarise by group"),
        "{:?}",
        win.texts
    );
    assert!(win.texts.iter().any(|t| t == "GROUP BY"), "{:?}", win.texts);

    assert_eq!(win.preview_columns(), ["house_age", "n"]);
    // The warm preview holds the whole table, so the counts are every row's.
    assert_eq!(sum_of(&win, "n"), SAMPLE_ROWS);
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(
        kept[0].name,
        format!("{}_summarised_by_house_age", win.table())
    );
}

#[test]
fn summarise_rows_starts_from_the_menu_and_the_palette_with_the_same_defaults() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Summarise by group");
        win.settle();
    });
    let draft = win.making().expect("the menu began it");
    assert_eq!(draft.value("group_by"), Some("house_age"));
    assert_eq!(draft.value("aggregates"), Some("count(*) AS n"));
    win.key(egui::Key::Escape);
    assert!(win.making().is_none());

    win.focus_grid();
    until_making(&mut win, |win| win.palette("summarise-rows"));
    let draft = win.making().expect("the palette began it");
    assert_eq!(draft.value("group_by"), Some("house_age"));
    assert_eq!(draft.value("aggregates"), Some("count(*) AS n"));
}

#[test]
fn the_form_adds_a_value_and_a_group_and_the_name_stays() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    summarise_with_key(&mut win, "house_age");

    win.click_text("+ value");
    win.settle();
    click_exact(&mut win, "avg(median_income)");
    answered(&mut win);
    let draft = win.making().expect("still being made");
    assert_eq!(
        draft.value("aggregates"),
        Some("count(*) AS n, avg(median_income) AS avg_median_income")
    );
    assert_eq!(
        win.preview_columns(),
        ["house_age", "n", "avg_median_income"]
    );

    // The value's function is a chip of its own.
    click_exact(&mut win, "avg");
    win.settle();
    click_exact(&mut win, "sum");
    answered(&mut win);
    assert_eq!(
        win.making().expect("still being made").value("aggregates"),
        Some("count(*) AS n, sum(median_income) AS sum_median_income")
    );

    win.click_text("+ group");
    win.settle();
    click_exact(&mut win, "by latitude");
    answered(&mut win);
    assert_eq!(
        win.making().expect("still being made").value("group_by"),
        Some("house_age, latitude")
    );
    assert_eq!(
        win.preview_columns(),
        ["house_age", "latitude", "n", "sum_median_income"]
    );

    // A group's chip takes it off again.
    click_exact(&mut win, "latitude \u{00d7}");
    answered(&mut win);
    assert_eq!(
        win.making().expect("still being made").value("group_by"),
        Some("house_age")
    );
    click_exact(&mut win, "+ group");
    win.settle();
    click_exact(&mut win, "by latitude");
    answered(&mut win);

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(
        kept[0].name,
        format!("{}_summarised_by_house_age", win.table())
    );
}

#[test]
fn the_select_lists_are_typed_as_text_and_a_constant_is_refused() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    summarise_with_key(&mut win, "house_age");
    assert!(!win.grid_faded());

    retype(
        &mut win,
        AGGREGATES_FIELD,
        "count(*) AS rows, max(population) AS most",
    );
    assert_eq!(win.preview_columns(), ["house_age", "rows", "most"]);
    assert_eq!(sum_of(&win, "rows"), SAMPLE_ROWS);

    retype(&mut win, GROUP_BY_FIELD, "2");
    let said = win.said().unwrap_or_default();
    assert!(said.contains("constant"), "arc's reason: {said:?}");
    assert!(win.grid_faded(), "the last good rows stay, faded");
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty(), "a refused draft keeps nothing");
    assert!(win.making().is_some(), "the form stays open on a refusal");
}

#[test]
fn count_each_value_heads_the_header_menu_and_begins_the_frequency_table() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    win.header(
        "house_age",
        brightfield_shell::operation_ui::HeaderPart::Menu,
        brightfield_shell::operation_ui::header::Gesture::Secondary,
    );
    let drawn = win.app.chart_doc().header_drawn().clone();
    let pinned = drawn.pinned.expect("the menu pins a count of each value");
    assert_eq!(pinned.words, COUNT_EACH_VALUE);
    assert_eq!(pinned.key.as_deref(), Some("shift-f"));
    assert_eq!(pinned.sentence, None);
    // The pinned row is drawn above every row of the list, in a window of
    // ordinary height, so it is in reach without scrolling.
    let top_of = |win: &OpWindow, text: &str| {
        win.text_rects
            .iter()
            .rev()
            .find(|(drawn, _)| drawn.starts_with(text))
            .unwrap_or_else(|| panic!("no text {text:?} was drawn: {:?}", win.texts))
            .1
    };
    let pinned_at = top_of(&win, COUNT_EACH_VALUE);
    let first_listed = top_of(&win, &drawn.menu[0].words);
    assert!(
        pinned_at.bottom() <= first_listed.top(),
        "the pinned row {pinned_at:?} is above the list's first {first_listed:?}"
    );
    assert!(pinned_at.bottom() < 900.0, "{pinned_at:?}");

    // One click begins the frequency table on that column.
    until_making(&mut win, |win| {
        if !win.texts.iter().any(|t| t.starts_with(COUNT_EACH_VALUE)) {
            win.header(
                "house_age",
                brightfield_shell::operation_ui::HeaderPart::Menu,
                brightfield_shell::operation_ui::header::Gesture::Secondary,
            );
        }
        win.click_text(COUNT_EACH_VALUE);
        win.settle();
    });
    answered(&mut win);
    let draft = win.making().expect("the pinned row began it");
    assert_eq!(draft.long_name, "summarise-rows");
    assert_eq!(draft.value("group_by"), Some("house_age"));
    assert_eq!(draft.value("aggregates"), Some("count(*) AS n"));
    assert_eq!(win.preview_columns(), ["house_age", "n"]);
    assert_eq!(sum_of(&win, "n"), SAMPLE_ROWS);
}

/// Add the value `call` from *+ value* in one frame, with no frame after it,
/// so its read is still out when the next event comes.
fn add_value_at_once(win: &mut OpWindow, call: &str) {
    win.click_text("+ value");
    win.settle();
    let at = win
        .text_rects
        .iter()
        .find(|(drawn, _)| drawn == call)
        .unwrap_or_else(|| panic!("no offer {call:?} was drawn: {:?}", win.texts))
        .1
        .center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    win.run(vec![
        egui::Event::PointerMoved(at),
        button(true),
        button(false),
    ]);
}

/// A key press, as one frame's event.
fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn a_value_added_and_kept_at_once_is_kept_once_read() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    summarise_with_key(&mut win, "house_age");
    // Enter at once, as a person adding a value and keeping it does, with the
    // value's read still out: the window says it will keep it.
    add_value_at_once(&mut win, "avg(median_income)");
    win.run(vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert_eq!(win.said().as_deref(), Some(KEEPING_ONCE_READ));
    assert!(win.kept().is_empty(), "nothing is kept before the read");
    win.settle_reads();
    win.settle();
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "the Enter was kept to: {:?}", win.said());
    assert!(win.making().is_none(), "the form closes once kept");
    assert_ne!(
        win.said().as_deref(),
        Some(KEEPING_ONCE_READ),
        "the promise goes once it is kept"
    );
    assert!(
        kept[0]
            .statement
            .contains("avg(median_income) AS avg_median_income"),
        "the kept step holds the added value: {}",
        kept[0].statement
    );
}

#[test]
fn an_edit_after_enter_withdraws_the_keep_it_waited_on() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    summarise_with_key(&mut win, "house_age");
    add_value_at_once(&mut win, "avg(median_income)");
    win.run(vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert_eq!(win.said().as_deref(), Some(KEEPING_ONCE_READ));
    // The value's function changes before its read is in: what was asked to be
    // kept is no longer what is being made, so nothing is kept.
    let draft = win.making().expect("still being made");
    if let Some(making) = win.app.chart_doc_mut().making_mut() {
        making.draft.set(
            "aggregates",
            "count(*) AS n, sum(median_income) AS sum_median_income".to_string(),
        );
    }
    assert_ne!(win.making(), Some(draft));
    win.settle_reads();
    win.settle();
    assert!(win.kept().is_empty(), "the edit withdrew the keep");
    assert_eq!(
        win.making().expect("still being made").value("aggregates"),
        Some("count(*) AS n, sum(median_income) AS sum_median_income")
    );
    // Enter now keeps what is shown.
    win.key(egui::Key::Enter);
    win.settle_reads();
    win.settle();
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
}

#[test]
fn a_keep_waited_on_shows_the_refusal_of_its_read() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    summarise_with_key(&mut win, "house_age");
    // A constant grouped by, kept at once: arc refuses it once it is read.
    if let Some(making) = win.app.chart_doc_mut().making_mut() {
        making.draft.set("group_by", "2".to_string());
    }
    win.run(vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert_eq!(win.said().as_deref(), Some(KEEPING_ONCE_READ));
    win.settle_reads();
    win.settle();
    let said = win.said().unwrap_or_default();
    assert!(said.contains("constant"), "arc's reason is shown: {said:?}");
    assert!(win.kept().is_empty(), "a refused draft keeps nothing");
    assert!(win.making().is_some(), "the form stays open on a refusal");
}

#[test]
fn a_dedupe_saved_before_its_read_still_declines_a_table_without_duplicates() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.press("shift-u"));
    // Cmd+S while the dedupe is still read: its own handler decides, and
    // finds no duplicate, so nothing is kept or saved.
    win.run(vec![key_event(egui::Key::S, egui::Modifiers::COMMAND)]);
    win.settle_reads();
    win.settle();
    assert!(win.making().is_none());
    assert!(win.kept().is_empty(), "{:?}", win.kept());
    assert_eq!(
        win.said().as_deref(),
        Some(brightfield_shell::window::NO_DUPLICATE_ROWS)
    );
    assert!(
        !win.manifest_steps().iter().any(|s| s.contains("deduped")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn cmd_s_with_a_value_still_being_read_saves_the_step() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    summarise_with_key(&mut win, "house_age");
    add_value_at_once(&mut win, "avg(median_income)");
    win.run(vec![key_event(egui::Key::S, egui::Modifiers::COMMAND)]);
    // The read is still out, so the keep, and the save after it, wait for it.
    assert_eq!(win.said().as_deref(), Some(KEEPING_ONCE_READ));
    let step = format!("{}_summarised_by_house_age", win.table());
    assert!(
        !win.manifest_steps().contains(&step),
        "saved before the keep"
    );
    win.settle_reads();
    win.settle();
    assert!(
        win.making().is_none(),
        "the draft was kept: {:?}",
        win.said()
    );
    let steps = win.manifest_steps();
    assert!(
        steps.contains(&step),
        "the save waited for the keep and recorded {step}: {steps:?}"
    );
    assert!(
        win.model_of(&step).contains("avg_median_income"),
        "{}",
        win.model_of(&step)
    );
}

#[test]
fn a_wide_tables_last_value_is_in_reach() {
    let mut win = OpWindow::on_copy_of(WIDE);
    summarise_with_key(&mut win, "Domain");
    win.click_text("+ value");
    win.settle();
    let offers = |win: &OpWindow| -> Vec<(String, egui::Rect)> {
        win.text_rects
            .iter()
            .filter(|(t, _)| {
                t.starts_with("count(DISTINCT ") || t.starts_with("avg(") || t.starts_with("sum(")
            })
            .cloned()
            .collect()
    };
    let shown = offers(&win);
    assert!(!shown.is_empty(), "the menu lists values: {:?}", win.texts);
    // The list stands inside the window rather than running off its foot.
    let at = shown.last().expect("an offer").1;
    assert!(
        at.bottom() <= 900.0,
        "an offer is drawn past the window's foot: {at:?}"
    );
    // The last column's value is reached by scrolling the list.
    let last = "count(DISTINCT \"Open model weights?\")";
    let over = shown.first().expect("an offer").1.center() + egui::vec2(0.0, 60.0);
    for _ in 0..60 {
        if offers(&win)
            .iter()
            .any(|(t, r)| t == last && r.bottom() <= 900.0)
        {
            break;
        }
        win.run(vec![
            egui::Event::PointerMoved(over),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -120.0),
                modifiers: egui::Modifiers::default(),
                phase: egui::TouchPhase::Move,
            },
        ]);
    }
    win.settle();
    click_exact(&mut win, last);
    answered(&mut win);
    let aggregates = win
        .making()
        .expect("still being made")
        .value("aggregates")
        .unwrap_or_default()
        .to_string();
    assert!(
        aggregates.ends_with(
            "count(DISTINCT \"Open model weights?\") AS \"count_distinct_Open model weights?\""
        ),
        "{aggregates}"
    );
}

//! **A number on the shelf's x or y drawn as a summary.** A CSV of daily
//! weather, New chart, weather on x, wind on y, and bars: each kind of weather
//! stands at its average wind, and the y cell says so. The summary is changed
//! on that cell, by key and by click, and the saved chart holds it.
//!
//! `tests/data/daily_weather.csv` holds 641 days of rain whose wind comes to
//! 2,352, an average of 3.67, with 100 days of sun and 20 of snow.

use crate::support::scenes::{self, Window};

use std::collections::BTreeMap;

use arrow::array::{Float64Array, StringArray};
use arrow::compute::cast;
use arrow::datatypes::DataType;
use brightfield_shell::shelf::{
    Binding, ListTab, RowEdit, SettingRowDrawn, SettingValue, SUMMARY_ROW,
};
use brightfield_spec::ast::AggregateFunc;
use brightfield_spec::vocab::MarkKind;
use brightfield_workbench::channel::ShelfChannel;

const WEATHER: &str = "daily_weather.csv";

/// Put `word` on the cell `letter` opens, by its keys: the cell, a search, and
/// `Enter`.
fn put(win: &mut Window, letter: &'static str, word: &str) {
    win.press("e");
    win.press(letter);
    win.press("/");
    win.type_text(word);
    win.settle();
    win.press("enter");
    win.settle();
    while win.app.shelf_holds_keys() {
        win.press("escape");
    }
}

/// The weather file with a new chart over it, weather on x and wind on y.
fn new_chart(stem: &str) -> Window {
    let mut win = scenes::data_file_of(stem, WEATHER);
    win.press("cmd-alt-n");
    let ctx = win.ctx.clone();
    assert!(
        win.app.pick_suggestion(&ctx, 0),
        "no cell to pick: {:?}",
        win.app.four_square_cells()
    );
    win.settle();
    // The first suggestion is a histogram, whose counts give way to the wind.
    assert_eq!(cell(&win, ShelfChannel::Mark), "rectY");
    put(&mut win, "x", "weather");
    put(&mut win, "y", "wind");
    win
}

fn weather_bars(stem: &str) -> Window {
    let mut win = new_chart(stem);
    put(&mut win, "m", "barY");
    win
}

/// What the shelf's cell for `channel` says.
fn cell(win: &Window, channel: ShelfChannel) -> String {
    win.app
        .shelf_band()
        .expect("the chart has a shelf")
        .channels()
        .says(channel)
        .0
}

/// The height each kind of weather stands at, off the rows the chart's own
/// query returns.
fn heights(win: &mut Window) -> BTreeMap<String, f64> {
    let live = win
        .app
        .chart_doc_mut()
        .live_coordinator()
        .expect("the chart is live");
    let last = live.session().mark_count() - 1;
    let batches = live.chart_rows(last).expect("the bars' query runs");
    let mut out = BTreeMap::new();
    for batch in &batches {
        let schema = batch.schema();
        let group = schema.index_of("weather").expect("a weather column");
        let value = schema
            .index_of("wind")
            .or_else(|_| schema.index_of("__bf_count"))
            .expect("a wind or count column");
        let groups = cast(batch.column(group), &DataType::Utf8).expect("names");
        let groups = groups.as_any().downcast_ref::<StringArray>().unwrap();
        let values = cast(batch.column(value), &DataType::Float64).expect("numbers");
        let values = values.as_any().downcast_ref::<Float64Array>().unwrap();
        for i in 0..batch.num_rows() {
            let before = out.insert(groups.value(i).to_string(), values.value(i));
            assert!(before.is_none(), "{} is drawn twice", groups.value(i));
        }
    }
    out
}

fn rain(win: &mut Window) -> f64 {
    let heights = heights(win);
    assert_eq!(heights.len(), 3, "a bar a kind of weather: {heights:?}");
    heights["rain"]
}

/// Open the y cell's settings by key, on the summary row.
fn open_summary(win: &mut Window) {
    win.press("e");
    win.press("y");
    win.press("tab");
    let list = win.app.protocol_model().column_list().expect("y's list");
    assert_eq!(list.tab(), ListTab::Settings);
    assert_eq!(
        list.setting_cursor().map(|r| r.name),
        Some(SUMMARY_ROW),
        "the summary is y's first setting"
    );
}

fn close_list(win: &mut Window) {
    while win.app.shelf_holds_keys() {
        win.press("escape");
    }
}

fn drawn_summary(win: &Window) -> SettingRowDrawn {
    win.app
        .shelf_card_drawn()
        .and_then(|card| card.list.settings.iter().find(|r| r.name == SUMMARY_ROW))
        .cloned()
        .expect("the card drew the summary row")
}

/// Save the chart, open it again from its file, and answer its text.
fn save_and_reopen(win: &mut Window) -> String {
    let name = win.app.draft().expect("the chart is a draft").name.clone();
    win.press("cmd-s");
    for _ in 0..3 {
        win.settle();
    }
    let model = win.app.protocol_model();
    let dir = model
        .source()
        .expect("the Protocol has a folder")
        .dir
        .clone();
    let node = brightfield_protocol::chart_file::chart_node_id(&model.protocol, &name);
    let file = dir.join("charts").join(format!("{name}.yaml"));
    let text = std::fs::read_to_string(&file)
        .unwrap_or_else(|e| panic!("{} was not saved: {e}: {}", file.display(), win.said()));
    // Off the chart to the grid, and back to it by its row in the spine.
    win.press("cmd-alt-g");
    win.settle();
    win.expand_spine();
    let row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.label == name)
        .map(|r| r.rect.center())
        .expect("the spine has the chart's row");
    win.click(row);
    win.settle();
    assert_eq!(
        win.app.protocol_model().held_chart(),
        Some(&node),
        "{}",
        win.said()
    );
    text
}

/// What the saved bars' `y:` holds. A new chart is written in block form, so
/// its summary is on the line under the key.
fn saved_y(text: &str) -> &str {
    let mut lines = text.lines().map(str::trim);
    lines
        .find(|line| *line == "y:")
        .expect("y holds a summary, not a bare column");
    lines.next().expect("a line under y")
}

#[test]
fn bars_start_on_the_average_and_the_sum_is_chosen_by_key_saved_and_reopened() {
    let mut win = weather_bars("sumkey");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, average");
    assert!((rain(&mut win) - 3.67).abs() < 0.005);

    open_summary(&mut win);
    win.press("l");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, total");
    close_list(&mut win);
    assert!((rain(&mut win) - 2352.0).abs() < 1e-6);

    let text = save_and_reopen(&mut win);
    assert_eq!(saved_y(&text), "sum: wind", "{text}");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, total");
    assert!((rain(&mut win) - 2352.0).abs() < 1e-6);
}

#[test]
fn the_average_is_saved_and_reopened() {
    let mut win = weather_bars("sumavg");
    let text = save_and_reopen(&mut win);
    assert_eq!(saved_y(&text), "avg: wind", "{text}");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, average");
    assert!((rain(&mut win) - 3.67).abs() < 0.005);
}

#[test]
fn the_summary_is_changed_by_clicking_its_row_on_the_cell() {
    let mut win = weather_bars("sumclick");
    let at = win.app.shelf_drawn().expect("the shelf drew").cells[ShelfChannel::Y.index()];
    win.click(at.center());
    let tab = win
        .app
        .shelf_card_drawn()
        .and_then(|card| card.list.tabs.as_ref())
        .and_then(|strip| strip.tabs.iter().find(|t| t.tab == ListTab::Settings))
        .map(|t| t.word)
        .expect("the list drew a settings tab");
    win.click(tab.center());
    let row = drawn_summary(&win);
    win.click(row.value_rect.center());
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, total", "{}", win.said());
    close_list(&mut win);
    assert!((rain(&mut win) - 2352.0).abs() < 1e-6);
}

#[test]
fn every_summary_is_reached_by_key_and_reset_goes_back_to_the_average() {
    let mut win = weather_bars("sumsteps");
    open_summary(&mut win);
    for (said, stands) in [
        ("wind, total", 2352.0),
        ("wind, count", 641.0),
        ("wind, smallest", 3.0),
        ("wind, largest", 4.0),
    ] {
        win.press("l");
        assert_eq!(cell(&win, ShelfChannel::Y), said);
        assert!((rain(&mut win) - stands).abs() < 1e-6, "{said}");
    }
    win.key(egui::Key::Backspace);
    win.settle();
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, average");
    // None draws a bar a row again, and leaves the bare column.
    win.press("h");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind");
    assert_eq!(
        win.app.shelf_band().expect("a shelf").channels().y,
        Binding::Column("wind".to_string())
    );
}

#[test]
fn one_undo_takes_back_the_bars_with_the_average_they_started_on() {
    let mut win = weather_bars("sumundo");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, average");
    win.press("u");
    win.settle();
    assert_eq!(cell(&win, ShelfChannel::Mark), "rectY");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind");
}

#[test]
fn a_dot_draws_its_rows_until_a_summary_is_chosen_and_a_line_keeps_it() {
    let mut win = new_chart("sumdot");
    put(&mut win, "m", "dot");
    assert_eq!(cell(&win, ShelfChannel::Mark), "dot");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind", "a dot starts on rows");

    open_summary(&mut win);
    win.press("l");
    close_list(&mut win);
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, average");
    assert!((rain(&mut win) - 3.67).abs() < 0.005);

    put(&mut win, "m", "line");
    assert_eq!(cell(&win, ShelfChannel::Mark), "line");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, average");
    assert!((rain(&mut win) - 3.67).abs() < 0.005);
}

#[test]
fn a_new_column_keeps_the_summary_chosen_and_an_axis_of_names_has_no_summary_row() {
    let mut win = weather_bars("sumcolumn");
    let edit = |channel, word: &str| RowEdit {
        channel,
        row: SUMMARY_ROW,
        value: SettingValue::Word(word.to_string()),
    };
    assert!(win
        .app
        .chart_doc_mut()
        .set_axis_row(0, &edit(ShelfChannel::Y, "largest")));
    win.settle();
    put(&mut win, "y", "temp_max");
    assert_eq!(
        win.app.shelf_band().expect("a shelf").channels().y,
        Binding::Summary {
            func: AggregateFunc::Max,
            column: Some("temp_max".to_string()),
        }
    );

    win.press("e");
    win.press("x");
    win.press("tab");
    let list = win.app.protocol_model().column_list().expect("x's list");
    assert!(
        list.settings().iter().all(|r| r.name != SUMMARY_ROW),
        "weather, a column of names, offers a summary"
    );
    // The mark is still the bars the test drew.
    assert_eq!(
        MarkKind::from_wire(&cell(&win, ShelfChannel::Mark)),
        Some(MarkKind::BarY)
    );
}

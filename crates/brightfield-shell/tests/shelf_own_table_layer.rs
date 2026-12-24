//! **A second layer over the table the chart already reads.** One CSV of daily
//! weather and no other table: bars of average wind, and over them a line of
//! another summary, added by key and by click, drawn on the bars' axes, saved
//! and opened again.

use crate::shelf_summary::{cell, close_list, open_summary, put, save_and_reopen, weather_bars};
use crate::support::scenes::Window;

use brightfield_workbench::channel::ShelfChannel;

/// The layers the strip names, each as its mark, all over the one table.
fn marks(win: &Window) -> Vec<String> {
    let layers = win.app.shelf_layers();
    let table = layers[0].0.clone();
    assert!(layers.iter().all(|(t, _)| *t == table), "{layers:?}");
    layers.into_iter().map(|(_, mark)| mark).collect()
}

/// The figure each kind of weather stands at on `mark`, the plot's mark by its
/// place, with the column of figures found by `value`.
fn figures(win: &mut Window, mark: usize) -> Vec<(String, f64)> {
    use arrow::array::{Float64Array, StringArray};
    use arrow::compute::cast;
    use arrow::datatypes::DataType;
    let live = win
        .app
        .chart_doc_mut()
        .live_coordinator()
        .expect("the chart is live");
    let mut out = Vec::new();
    for batch in live.chart_rows(mark).expect("the mark's query runs") {
        let at = |name: &str| batch.schema().index_of(name).expect("the column");
        let names = cast(batch.column(at("weather")), &DataType::Utf8).expect("names");
        let names = names.as_any().downcast_ref::<StringArray>().unwrap();
        let wind = cast(batch.column(at("wind")), &DataType::Float64).expect("numbers");
        let wind = wind.as_any().downcast_ref::<Float64Array>().unwrap();
        out.extend((0..batch.num_rows()).map(|i| (names.value(i).to_string(), wind.value(i))));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn rain(win: &mut Window, mark: usize) -> f64 {
    let figures = figures(win, mark);
    assert_eq!(figures.len(), 3, "one figure a weather: {figures:?}");
    figures[0].1
}

fn mark_count(win: &mut Window) -> usize {
    let live = win.app.chart_doc_mut().live_coordinator().expect("live");
    live.session().mark_count()
}

/// The largest value the y axis reaches.
fn y_top(win: &Window) -> f64 {
    let doc = win.app.chart_doc();
    let scales = &doc.composed.plots[0].scales;
    scales
        .get(brightfield_render::channel::Channel::Y)
        .and_then(brightfield_render::scale::Scale::domain_max)
        .expect("a y axis of numbers")
}

/// Turn the layer just added into a line at the largest wind of each weather.
fn line_of_the_largest(win: &mut Window) {
    assert_eq!(
        cell(win, ShelfChannel::Y),
        "wind, average",
        "it starts on the bars' x and y"
    );
    put(win, "m", "line");
    assert_eq!(marks(win), ["barY", "line"]);
    open_summary(win);
    for _ in 0..3 {
        win.press("l");
    }
    close_list(win);
    assert_eq!(cell(win, ShelfChannel::Y), "wind, largest");
}

#[test]
fn a_line_goes_over_bars_of_the_same_table_by_key_and_both_hold_when_reopened() {
    let mut win = weather_bars("ownkey");
    let bars = mark_count(&mut win);
    win.press("e");
    win.press("a");
    assert_eq!(win.app.open_overlay(), Some("add-layer"), "{}", win.said());
    let choices = win.app.add_layer_choices().expect("the sheet");
    assert!(
        choices[0].contains("on this chart") && !choices[1..].iter().any(|c| c.contains("on this")),
        "the chart's own table leads, and it alone is marked: {choices:?}"
    );
    win.press("enter");
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(win.app.shelf_active_layer(), 1);
    assert!(win.app.shelf_holds_keys(), "the next key is the shelf's");
    assert_eq!(mark_count(&mut win), bars + 1);

    line_of_the_largest(&mut win);
    assert!((rain(&mut win, bars) - 4.0).abs() < 1e-9);
    assert!((rain(&mut win, bars - 1) - 3.67).abs() < 0.005);
    assert!(y_top(&win) >= 4.0, "the shared axis reaches the line");

    let text = save_and_reopen(&mut win);
    assert_eq!(text.matches("avg: wind").count(), bars, "{text}");
    assert_eq!(text.matches("max: wind").count(), 1, "{text}");
    assert!(
        !text.contains(".csv") && !text.contains(".parquet"),
        "{text}"
    );
    assert_eq!(marks(&win), ["barY", "line"]);
    assert!((rain(&mut win, bars) - 4.0).abs() < 1e-9);
    assert!((rain(&mut win, bars - 1) - 3.67).abs() < 0.005);
    win.app.select_shelf_layer(1);
    win.settle();
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, largest");
}

#[test]
fn a_line_goes_over_bars_of_the_same_table_by_click() {
    let mut win = weather_bars("ownclick");
    let strip = win.app.shelf_layer_strip_drawn().expect("the strip drew");
    let add = strip.add_layer.expect("+ Add layer drew");
    win.click(add.center());
    assert_eq!(win.app.open_overlay(), Some("add-layer"));
    let confirm = win
        .drawn
        .iter()
        .filter(|(_, text)| text == "Add layer")
        .map(|(rect, _)| *rect)
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the sheet's button");
    win.click(confirm.center());
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(marks(&win), ["barY", "dot"]);
    line_of_the_largest(&mut win);
}

/// The line passes through the figure the bars stand at, and is still a layer
/// of its own: a change of its column leaves the bars'.
#[test]
fn a_layer_at_the_same_figures_as_the_bars_is_still_its_own() {
    let mut win = weather_bars("ownsame");
    win.press("e");
    win.press("a");
    win.press("enter");
    put(&mut win, "m", "line");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, average");
    put(&mut win, "y", "temp_max");
    assert_eq!(cell(&win, ShelfChannel::Y), "temp_max, average");
    win.app.select_shelf_layer(0);
    win.settle();
    assert_eq!(cell(&win, ShelfChannel::Mark), "barY");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, average");
}

#[test]
fn undo_takes_the_layer_off_and_the_key_types_in_a_search() {
    let mut win = weather_bars("ownundo");
    win.press("e");
    win.press("a");
    win.press("enter");
    assert_eq!(marks(&win), ["barY", "dot"]);
    win.press("u");
    win.settle();
    assert_eq!(marks(&win), ["barY"]);

    // With the list's search taking the keys, the letter is text.
    win.press("y");
    win.press("/");
    win.press("a");
    assert_eq!(win.app.open_overlay(), None);
    win.press("escape");
    // With the list open and no search, it opens the sheet.
    win.press("a");
    assert_eq!(win.app.open_overlay(), Some("add-layer"));
}

//! **A column on a text mark's label and on a dot's size, from the shelf.** The
//! same CSV of daily weather: bars of each weather's average wind with the
//! figure printed over each bar, and a scatter whose dots a third column sizes,
//! by key and by click, saved and opened again. The label's cell is there while
//! the mark is a text and the size's while it is a dot.

use std::collections::BTreeMap;

use arrow::array::{Float64Array, StringArray};
use arrow::compute::cast;
use arrow::datatypes::DataType;
use brightfield_engine::ColumnProfile;
use brightfield_protocol::chart_text::write_chart_edit;
use brightfield_render::channel::Channel;
use brightfield_shell::app::CHART;
use brightfield_shell::capture::render_composed;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::shelf_edit::{
    put_column_layer, put_label_layer, put_mark, put_mark_layer, put_size_layer, put_summary,
    RuleWritten, ShelfRefusal,
};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{AggregateFunc, Spec};
use brightfield_spec::edit::ChartEdit;
use brightfield_spec::layout::PlotAxis;
use brightfield_spec::parse::{parse_spec, Format};
use brightfield_spec::vocab::MarkKind;
use brightfield_workbench::channel::{ShelfChannel, EMPTY_CELL_WIDTH};
use brightfield_workbench::PaneKey;

use crate::shelf_mark_list::col;
use crate::shelf_summary::{
    cell, close_list, new_chart, open_summary, put, save_and_reopen, weather_bars,
};
use crate::support::scenes::Window;

/// The channels the band drew a cell for on the last frame.
fn cells(win: &Window) -> Vec<ShelfChannel> {
    let drawn = win.app.shelf_drawn().expect("the shelf drew");
    assert_eq!(drawn.cells.len(), drawn.channels.len());
    drawn.channels.clone()
}

fn with(own: ShelfChannel) -> Vec<ShelfChannel> {
    let mut all = ShelfChannel::STANDING.to_vec();
    all.push(own);
    all
}

fn layers(win: &Window) -> Vec<String> {
    let layers = win.app.shelf_layers();
    layers.into_iter().map(|(_, mark)| mark).collect()
}

fn focus_chart(win: &mut Window) {
    assert!(win.app.focus_pane(PaneKey::new(CHART)));
    win.settle();
}

fn mark_count(win: &mut Window) -> usize {
    let live = win.app.chart_doc_mut().live_coordinator().expect("live");
    live.session().mark_count()
}

/// The column `value` of the rows the plot's mark `mark` draws, by weather.
fn by_weather(win: &mut Window, mark: usize, value: &str) -> BTreeMap<String, f64> {
    let live = win.app.chart_doc_mut().live_coordinator().expect("live");
    let mut out = BTreeMap::new();
    for batch in live.chart_rows(mark).expect("the mark's query runs") {
        let at = |name: &str| {
            let found = batch.schema().index_of(name);
            found.unwrap_or_else(|_| panic!("no {name} in {:?}", batch.schema()))
        };
        let names = cast(batch.column(at("weather")), &DataType::Utf8).expect("names");
        let names = names.as_any().downcast_ref::<StringArray>().unwrap();
        let values = cast(batch.column(at(value)), &DataType::Float64).expect("numbers");
        let values = values.as_any().downcast_ref::<Float64Array>().unwrap();
        for i in 0..batch.num_rows() {
            let twice = out.insert(names.value(i).to_string(), values.value(i));
            assert!(twice.is_none(), "{} is drawn twice", names.value(i));
        }
    }
    out
}

/// Click `channel`'s cell, and then the row of its list that reads `word`.
fn put_by_click(win: &mut Window, channel: ShelfChannel, word: &str) {
    let at = win.app.shelf_drawn().expect("the shelf drew").cells[channel.index()];
    win.click(at.center());
    win.settle();
    let row = win
        .app
        .shelf_card_drawn()
        .and_then(|card| card.list.rows.iter().find(|r| r.column == word))
        .map(|r| r.rect.center())
        .unwrap_or_else(|| panic!("{word} is not a row in sight"));
    win.click(row);
    win.settle();
    while win.app.shelf_holds_keys() {
        win.press("escape");
    }
}

fn add_own_layer(win: &mut Window) {
    win.press("e");
    win.press("a");
    win.press("enter");
    assert_eq!(layers(win), ["barY", "dot"], "{}", win.said());
}

#[test]
fn each_bar_carries_its_value_by_key_and_the_bars_stay_when_reopened() {
    let mut win = weather_bars("labelkey");
    let bars = mark_count(&mut win);
    let stood = by_weather(&mut win, bars - 1, "wind");
    assert_eq!(cells(&win), ShelfChannel::STANDING, "a bar has neither");

    add_own_layer(&mut win);
    assert_eq!(cells(&win), with(ShelfChannel::Size));
    put(&mut win, "m", "text");
    assert_eq!(layers(&win), ["barY", "text"]);
    assert_eq!(cells(&win), with(ShelfChannel::Label));
    assert_eq!(cell(&win, ShelfChannel::Label), "wind, average");
    assert_eq!(by_weather(&mut win, bars - 1, "wind"), stood, "the bars");
    assert_eq!(by_weather(&mut win, bars, "__bf_label"), stood, "labels");

    let text = save_and_reopen(&mut win);
    assert!(!text.contains("__bf"), "{text}");
    assert_eq!(text.matches("avg: wind").count(), bars + 2, "{text}");
    assert_eq!(layers(&win), ["barY", "text"]);
    assert_eq!(by_weather(&mut win, bars - 1, "wind"), stood);
    assert_eq!(by_weather(&mut win, bars, "__bf_label"), stood);
    win.app.select_shelf_layer(1);
    win.settle();
    assert_eq!(cell(&win, ShelfChannel::Label), "wind, average");
}

#[test]
fn each_bar_carries_another_columns_figure_by_click() {
    let mut win = weather_bars("labelclick");
    let bars = mark_count(&mut win);
    let stood = by_weather(&mut win, bars - 1, "wind");
    add_own_layer(&mut win);
    put(&mut win, "m", "text");
    put_by_click(&mut win, ShelfChannel::Label, "temp_max");
    assert_eq!(cell(&win, ShelfChannel::Label), "temp_max, average");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, average", "it stands");
    let labels = by_weather(&mut win, bars, "__bf_label");
    assert_eq!(labels.len(), 3, "a label a bar: {labels:?}");
    assert!(labels["rain"] > 10.0 && labels != stood, "{labels:?}");
    assert_eq!(by_weather(&mut win, bars, "wind"), stood);

    // Its column stays when the axis's summary is taken out and put back.
    open_summary(&mut win);
    win.press("h");
    assert_eq!(cell(&win, ShelfChannel::Label), "temp_max");
    win.press("l");
    close_list(&mut win);
    assert_eq!(cell(&win, ShelfChannel::Label), "temp_max, average");
    assert_eq!(by_weather(&mut win, bars, "__bf_label"), labels);

    // The group's own name labels a bar as it stands.
    put_by_click(&mut win, ShelfChannel::Label, "weather");
    assert_eq!(cell(&win, ShelfChannel::Label), "weather");
    let text = save_and_reopen(&mut win);
    assert!(text.contains("text: weather"), "{text}");
}

#[test]
fn a_scatters_dots_are_sized_by_a_third_column_by_key_and_hold_when_reopened() {
    let mut win = new_chart("sizekey");
    put(&mut win, "m", "dot");
    assert_eq!(cells(&win), with(ShelfChannel::Size));
    let says = |win: &Window| {
        let band = win.app.shelf_band().expect("a shelf");
        band.channels().says(ShelfChannel::Size)
    };
    assert!(says(&win).1, "no column sizes the dots yet");
    let radius = |win: &Window| {
        let plot = &win.app.chart_doc().composed.plots[0];
        plot.scales.get(Channel::R).is_some()
    };
    assert!(!radius(&win));

    put(&mut win, "s", "temp_max");
    assert_eq!(says(&win), ("temp_max".to_string(), false));
    assert!(radius(&win), "the dots have a scale of sizes");

    let text = save_and_reopen(&mut win);
    assert!(text.contains("r: temp_max"), "{text}");
    assert_eq!(cell(&win, ShelfChannel::Size), "temp_max");
    assert!(radius(&win));

    // One undo is one column.
    focus_chart(&mut win);
    put(&mut win, "s", "wind");
    assert_eq!(cell(&win, ShelfChannel::Size), "wind");
    win.press("u");
    win.settle();
    assert_eq!(cell(&win, ShelfChannel::Size), "temp_max");
}

/// With nothing on it the size's cell leaves its room to the columns' names, and
/// it is a full one from when its list opens, so no cell moves under the cursor.
#[test]
fn a_size_cell_is_small_until_its_list_opens() {
    let mut win = new_chart("sizesmall");
    put(&mut win, "m", "dot");
    let widths = |win: &Window| -> Vec<f32> {
        let drawn = win.app.shelf_drawn().expect("the shelf drew");
        drawn.cells.iter().map(|c| c.width().round()).collect()
    };
    let small = widths(&win);
    assert_eq!(small[4], EMPTY_CELL_WIDTH, "{small:?}");
    assert!(small[1] > small[4], "{small:?}");
    win.press("e");
    win.press("s");
    let opened = widths(&win);
    assert_eq!(opened[4], opened[1], "{opened:?}");
    win.press("j");
    win.settle();
    assert_eq!(widths(&win), opened, "a column is previewed");
    close_list(&mut win);
    assert_eq!(widths(&win), small);
    put(&mut win, "s", "temp_max");
    assert_eq!(widths(&win), opened);
}

#[test]
fn a_scatters_dots_are_sized_by_click() {
    let mut win = new_chart("sizeclick");
    put(&mut win, "m", "dot");
    put_by_click(&mut win, ShelfChannel::Size, "temp_max");
    assert_eq!(cell(&win, ShelfChannel::Size), "temp_max");
}

#[test]
fn a_cells_key_answers_only_while_the_cell_is_drawn() {
    let mut win = weather_bars("ownkeys");
    let open = |win: &Window| win.app.shelf_band().expect("a shelf").active();
    for key in ["t", "s"] {
        win.press("e");
        win.press(key);
        assert_eq!(open(&win), None, "a bar has no {key} cell");
        win.press("x");
        win.press(key);
        assert_eq!(open(&win), Some(ShelfChannel::X), "{key} from a list");
        close_list(&mut win);
    }
    win.press("e");
    win.press("c");
    win.press("l");
    assert_eq!(open(&win), Some(ShelfChannel::Colour), "colour is last");
    close_list(&mut win);

    put(&mut win, "m", "text");
    win.press("e");
    win.press("c");
    win.press("l");
    assert_eq!(open(&win), Some(ShelfChannel::Label));
    // Taken back, the text is a bar again and its cell goes with it.
    win.press("u");
    win.settle();
    assert_eq!(cells(&win), ShelfChannel::STANDING);
    assert_eq!(open(&win), Some(ShelfChannel::Mark));
    let list = win.app.protocol_model().column_list().expect("a list");
    assert_eq!(list.channel(), ShelfChannel::Mark);
}

/// The cells are the kept mark's while the list's cursor passes over others.
#[test]
fn a_mark_under_the_cursor_leaves_the_cells_as_they_are() {
    let mut win = weather_bars("ownpreview");
    win.press("e");
    win.press("m");
    win.press("/");
    win.type_text("text");
    win.settle();
    assert_eq!(cell(&win, ShelfChannel::Mark), "text", "previewed");
    assert_eq!(cells(&win), ShelfChannel::STANDING);
    win.press("enter");
    win.settle();
    assert_eq!(cells(&win), with(ShelfChannel::Label));
}

#[test]
fn a_label_follows_the_summary_it_repeats_and_leaves_with_the_text() {
    let mut win = weather_bars("labelfollows");
    put(&mut win, "m", "text");
    open_summary(&mut win);
    win.press("l");
    close_list(&mut win);
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, total");
    assert_eq!(cell(&win, ShelfChannel::Label), "wind, total");
    put(&mut win, "y", "temp_max");
    assert_eq!(cell(&win, ShelfChannel::Label), "temp_max, total");
    let marks = mark_count(&mut win);
    let text = save_and_reopen(&mut win);
    assert_eq!(text.matches("sum: temp_max").count(), 2 * marks, "{text}");
    // Its row in the spine was clicked, so the keys go back to the chart.
    focus_chart(&mut win);
    put(&mut win, "m", "barY");
    assert_eq!(cell(&win, ShelfChannel::Mark), "barY");
    assert_eq!(cell(&win, ShelfChannel::Y), "temp_max, total");
    let text = save_and_reopen_saved(&mut win);
    assert!(!text.contains("text:"), "{text}");
}

/// Save a chart that has a file already, and answer its text.
fn save_and_reopen_saved(win: &mut Window) -> String {
    win.press("cmd-s");
    for _ in 0..3 {
        win.settle();
    }
    let model = win.app.protocol_model();
    let charts = model.source().expect("a folder").dir.join("charts");
    let file = std::fs::read_dir(charts)
        .expect("the charts folder")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "yaml"))
        .expect("the chart's file");
    std::fs::read_to_string(file).expect("the chart's text")
}

// ---------------------------------------------------------------------------
// The edits, on a spec: what each writes, in order, and what is refused.
// ---------------------------------------------------------------------------

fn table() -> Vec<ColumnProfile> {
    vec![
        col("date", "DATE"),
        col("at", "TIMESTAMP"),
        col("weather", "VARCHAR"),
        col("station", "VARCHAR"),
        col("wind", "DOUBLE"),
        col("rain", "DOUBLE"),
    ]
}

fn root() -> ComponentPath {
    ComponentPath("root".to_string())
}

fn chart(marks: &str) -> (String, Spec) {
    let text = format!("data:\n  t: {{ file: t.csv }}\nplot:\n{marks}");
    let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
    (text, spec)
}

/// Write `edits` into `text` one at a time, as Save does, and answer the text,
/// which reads back as `spec`.
fn written(text: &str, edits: &[ChartEdit], spec: &Spec) -> String {
    let text = edits.iter().fold(text.to_string(), |text, edit| {
        write_chart_edit(&text, edit).unwrap_or_else(|e| panic!("{edit:?}: {e}\n{text}"))
    });
    let read = parse_spec(&text, Format::Yaml).expect("reads back").spec;
    assert_eq!(read.root, spec.root, "{text}");
    text
}

const LABELLED: &str = "  - mark: text\n    data: { from: t }\n    x: weather\n    y: { avg: wind }\n    text: { avg: wind }\n";

#[test]
fn a_label_over_bars_across_is_moved_past_their_ends() {
    for (bars, x, y, offset) in [
        ("barY", "weather", "{ avg: wind }", "dy: -8"),
        ("barX", "{ avg: wind }", "weather", "dx: 18"),
    ] {
        let mark = |kind: &str| {
            format!("  - mark: {kind}\n    data: {{ from: t }}\n    x: {x}\n    y: {y}\n")
        };
        let (text, mut spec) = chart(&format!("{}{}", mark(bars), mark("dot")));
        let before = spec.clone();
        let edits =
            put_mark_layer(&mut spec, &root(), 1, MarkKind::Text, &table()).expect("a text");
        let now = written(&text, &edits, &spec);
        assert!(now.contains(offset), "{now}");
        // And a mark that stops being a text leaves nothing behind.
        let edits = put_mark_layer(&mut spec, &root(), 1, MarkKind::Dot, &table()).expect("a dot");
        written(&now, &edits, &spec);
        assert_eq!(spec.root, before.root);
    }
    // Alone on its plot a label has nothing to clear.
    let (text, mut spec) =
        chart("  - mark: dot\n    data: { from: t }\n    x: rain\n    y: wind\n");
    let edits = put_mark(&mut spec, &root(), MarkKind::Text, &table()).expect("a text");
    let now = written(&text, &edits, &spec);
    assert!(now.contains("text: wind") && !now.contains("dy:"), "{now}");
}

#[test]
fn each_edit_to_a_labelled_axis_leaves_a_file_that_reads_back() {
    let old = RuleWritten::default();
    let (mut text, mut spec) = chart(LABELLED);
    let mut step = |expect: &str, edit: &dyn Fn(&mut Spec) -> Vec<ChartEdit>| {
        let edits = edit(&mut spec);
        text = written(&text, &edits, &spec);
        let label = text.lines().map(str::trim).find(|l| l.starts_with("text:"));
        // Save writes a map in the file's own spacing.
        let bare = |s: &str| s.replace(' ', "");
        assert_eq!(label.map(bare), Some(bare(expect)), "{text}");
    };
    let summary = |func| {
        let old = old.clone();
        move |spec: &mut Spec| {
            put_summary(spec, &root(), 0, PlotAxis::Y, func, &old, &table()).expect("a summary")
        }
    };
    let column = |axis, name: &'static str| {
        let old = old.clone();
        move |spec: &mut Spec| {
            put_column_layer(spec, &root(), 0, axis, name, &table(), &old).expect("a column")
        }
    };
    let label = |name: &'static str| {
        move |spec: &mut Spec| put_label_layer(spec, &root(), 0, name, &table()).expect("a label")
    };
    step("text: { max: wind }", &summary(Some(AggregateFunc::Max)));
    step("text: wind", &summary(None));
    step("text: { avg: wind }", &summary(Some(AggregateFunc::Avg)));
    step("text: { avg: rain }", &label("rain"));
    // A label of its own stays when the axis moves.
    step("text: { avg: rain }", &column(PlotAxis::X, "station"));
    step("text: rain", &summary(None));
    // And is summarised with the axis again.
    step("text: { max: rain }", &summary(Some(AggregateFunc::Max)));
    step("text: rain", &summary(None));
    step("text: station", &label("station"));
    // The group's name follows the groups.
    step("text: station", &summary(Some(AggregateFunc::Sum)));
    step("text: weather", &column(PlotAxis::X, "weather"));
}

#[test]
fn a_count_of_rows_gives_way_to_a_column_that_can_be_printed() {
    let (text, mut spec) = chart(
        "  - mark: text\n    data: { from: t }\n    x: { avg: wind }\n    y: at\n    text: { count: }\n",
    );
    let old = RuleWritten::default();
    let edits =
        put_summary(&mut spec, &root(), 0, PlotAxis::X, None, &old, &table()).expect("no summary");
    let now = written(&text, &edits, &spec);
    assert!(now.contains("text: wind"), "{now}");
}

/// A file's own label may be the largest or smallest of a column of dates or
/// words, which has no figure to work out.
#[test]
fn a_files_own_label_is_a_groups_latest_date_or_first_word() {
    for (label, rain, sun) in [
        ("{ max: day }", "2024-02-01", "2024-03-01"),
        ("{ min: city }", "Bergen", "Cairo"),
        ("{ max: wind }", "5.0", "2.0"),
    ] {
        let text = format!(
            r#"
data:
  t:
    query: "SELECT * FROM (VALUES ('rain', DATE '2024-01-01', 'Oslo', 3.0::DOUBLE), ('rain', DATE '2024-02-01', 'Bergen', 5.0::DOUBLE), ('sun', DATE '2024-03-01', 'Cairo', 2.0::DOUBLE)) v(weather, day, city, wind)"
plot:
  - mark: text
    data: {{ from: t }}
    x: weather
    y: {{ avg: wind }}
    text: {label}
"#
        );
        let mut live = LiveDashboard::load_str(&text, None).expect("loads live");
        let mut said = BTreeMap::new();
        for batch in live.coordinator().chart_rows(0).expect("the query runs") {
            let words = |name: &str| {
                let at = batch.schema().index_of(name).expect("the column");
                let read = cast(batch.column(at), &DataType::Utf8).expect("words");
                let read = read.as_any().downcast_ref::<StringArray>().unwrap();
                let all: Vec<String> = read.iter().flatten().map(str::to_string).collect();
                all
            };
            said.extend(words("weather").into_iter().zip(words("__bf_label")));
        }
        let expected = [("rain", rain), ("sun", sun)];
        let expected = expected.map(|(group, word)| (group.to_string(), word.to_string()));
        assert_eq!(said, BTreeMap::from(expected), "{label}");
    }
}

#[test]
fn a_column_the_mark_cannot_use_is_refused_and_the_chart_is_left_alone() {
    let (_, mut spec) = chart(LABELLED);
    let before = spec.clone();
    for (column, refused) in [
        ("station", ShelfRefusal::LabelSplitsSummary),
        ("at", ShelfRefusal::NotALabel("at".into())),
        ("snow", ShelfRefusal::NoSuchColumn("snow".into())),
    ] {
        let put = put_label_layer(&mut spec, &root(), 0, column, &table());
        assert_eq!(put, Err(refused));
    }
    assert_eq!(spec, before);
    assert_eq!(
        put_size_layer(&mut spec, &root(), 0, "rain", &table()),
        Ok(Vec::new()),
        "a text has no size"
    );

    let (_, mut spec) = chart("  - mark: dot\n    data: { from: t }\n    x: rain\n    y: wind\n");
    assert_eq!(
        put_size_layer(&mut spec, &root(), 0, "weather", &table()),
        Err(ShelfRefusal::SizeNeedsNumbers("weather".into()))
    );
    let (_, mut spec) =
        chart("  - mark: dot\n    data: { from: t }\n    x: weather\n    y: { avg: wind }\n");
    assert_eq!(
        put_size_layer(&mut spec, &root(), 0, "rain", &table()),
        Err(ShelfRefusal::SizeSplitsSummary { counts_rows: false })
    );
}

/// A dot sized by a column becomes a bar on its average, which has no size.
#[test]
fn a_size_leaves_with_the_dot_and_one_number_stays() {
    for (size, stays) in [("rain", false), ("7", true)] {
        let (text, mut spec) = chart(&format!(
            "  - mark: dot\n    data: {{ from: t }}\n    x: weather\n    y: wind\n    r: {size}\n"
        ));
        let edits = put_mark(&mut spec, &root(), MarkKind::BarY, &table()).expect("a bar");
        let now = written(&text, &edits, &spec);
        assert!(now.contains("avg: wind"), "{now}");
        assert_eq!(now.contains("r: 7"), stays, "{now}");
        assert!(!now.contains("r: rain"), "{now}");
    }
}

#[test]
fn a_ghost_and_the_dots_over_it_are_sized_together() {
    let (text, mut spec) = chart(
        "  - mark: dot\n    data: { from: t }\n    x: rain\n    y: wind\n    fill: \"#cccccc\"\n  - mark: dot\n    data: { from: t, filterBy: $brush }\n    x: rain\n    y: wind\n",
    );
    let edits = put_size_layer(&mut spec, &root(), 0, "wind", &table()).expect("a size");
    let now = written(&text, &edits, &spec);
    assert_eq!(now.matches("r: wind").count(), 2, "{now}");
}

/// The chart as it is drawn, against its committed picture.
fn matches_its_picture(win: &Window, name: &str) {
    let image = render_composed(&win.app.chart_doc().composed, 1.0).expect("the chart draws");
    crate::support::gpu_jitter::image_snapshot(&image, name);
}

/// The pixels left between the end of the longest bar, `channel` its value, and
/// the frame its label would be cut at.
fn room_past_the_longest_bar(win: &mut Window, bars: usize, channel: Channel) -> f64 {
    let averages = by_weather(win, bars, "wind");
    let longest = averages.values().copied().fold(f64::MIN, f64::max);
    let plot = &win.app.chart_doc().composed.plots[0];
    let end = plot.scales.get(channel).expect("a scale").map_f64(longest);
    if channel == Channel::X {
        plot.layout.plot_x_end() - end
    } else {
        end - plot.layout.plot_y_start()
    }
}

/// Each figure stands clear of the end of its bar, the tallest bar's included.
#[test]
fn a_value_over_each_bar_baseline() {
    let mut win = weather_bars("labelpicture");
    add_own_layer(&mut win);
    put(&mut win, "m", "text");
    assert_eq!(layers(&win), ["barY", "text"]);
    assert_eq!(cell(&win, ShelfChannel::Label), "wind, average");
    let bars = mark_count(&mut win) - 2;
    let room = room_past_the_longest_bar(&mut win, bars, Channel::Y);
    assert!(room >= 16.0, "the tallest bar's figure has {room} pixels");
    matches_its_picture(&win, "shelf_label_over_bars");
}

/// Bars that run across have their figures past their right ends.
#[test]
fn a_value_past_each_bar_across_baseline() {
    let mut win = new_chart("labelacross");
    put(&mut win, "m", "dot");
    put(&mut win, "x", "wind");
    put(&mut win, "y", "weather");
    put(&mut win, "m", "barX");
    assert_eq!(cell(&win, ShelfChannel::X), "wind, average");
    win.press("e");
    win.press("a");
    win.press("enter");
    put(&mut win, "m", "text");
    assert_eq!(layers(&win), ["barX", "text"]);
    let bars = mark_count(&mut win) - 2;
    let room = room_past_the_longest_bar(&mut win, bars, Channel::X);
    assert!(room >= 28.0, "the longest bar's figure has {room} pixels");
    matches_its_picture(&win, "shelf_label_over_bars_across");
}

#[test]
fn dots_sized_by_a_third_column_baseline() {
    let mut win = new_chart("sizepicture");
    put(&mut win, "m", "dot");
    put(&mut win, "x", "date");
    put(&mut win, "y", "temp_max");
    put(&mut win, "s", "wind");
    assert_eq!(cell(&win, ShelfChannel::X), "date");
    assert_eq!(cell(&win, ShelfChannel::Y), "temp_max");
    assert_eq!(cell(&win, ShelfChannel::Size), "wind");
    matches_its_picture(&win, "shelf_dots_sized_by_a_column");
}

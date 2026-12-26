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
use brightfield_protocol::chart_text::write_chart_edit;
use brightfield_protocol::layout::Flow;
use brightfield_render::scale::{own_diverging_range, ScaleSet};
use brightfield_shell::design::Mode;
use brightfield_shell::shelf::{
    Binding, ChannelSettings, ColourScaleWrite, ListTab, RowEdit, SettingRowDrawn, SettingValue,
    ShelfChannels, RANGE_ROW, SCALE_ROW, SUMMARY_ROW,
};
use brightfield_shell::shelf_edit::{
    put_colour, put_colour_scale, put_column_layer, put_mark, put_summary, RuleWritten,
    ShelfRefusal,
};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{AggregateFunc, PlotNode, Spec};
use brightfield_spec::edit::{plot_at_path, ChartEdit};
use brightfield_spec::layout::{
    resolve_colour_domain, resolve_colour_scale_log, resolve_colour_scale_quantize,
    resolve_colour_steps, PlotAxis,
};
use brightfield_spec::parse::{parse_spec, Format};
use brightfield_spec::vocab::MarkKind;
use brightfield_workbench::channel::ShelfChannel;

const WEATHER: &str = "daily_weather.csv";

/// Put `word` on the cell `letter` opens, by its keys: the cell, a search, and
/// `Enter`.
pub fn put(win: &mut Window, letter: &'static str, word: &str) {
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
pub fn new_chart(stem: &str) -> Window {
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

pub fn weather_bars(stem: &str) -> Window {
    let mut win = new_chart(stem);
    put(&mut win, "m", "barY");
    win
}

/// What the shelf's cell for `channel` says.
pub fn cell(win: &Window, channel: ShelfChannel) -> String {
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
pub fn open_summary(win: &mut Window) {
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

pub fn close_list(win: &mut Window) {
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
pub fn save_and_reopen(win: &mut Window) -> String {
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
        ("wind, smallest", 3.0),
        ("wind, largest", 4.0),
        ("wind, count", 641.0),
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

// ---------------------------------------------------------------------------
// The edits themselves, over a chart file's text
// ---------------------------------------------------------------------------

fn parsed(text: &str) -> Spec {
    parse_spec(text, Format::Yaml)
        .unwrap_or_else(|e| panic!("{e:?}\n{text}"))
        .spec
}

fn plot_of(spec: &Spec) -> &PlotNode {
    plot_at_path(spec, "root").expect("the file is one plot")
}

fn columns() -> Vec<brightfield_engine::ColumnProfile> {
    use crate::support::orders_protocol::column;
    vec![
        column("weather", "VARCHAR"),
        column("month", "VARCHAR"),
        column("wind", "DOUBLE"),
        column("goal", "DOUBLE"),
    ]
}

/// Make `change` to the chart `text` holds, save each of its edits in order, and
/// answer the file. What it reads back as is what the window was drawing.
fn after(
    text: &str,
    change: impl FnOnce(&mut Spec, &ComponentPath) -> Result<Vec<ChartEdit>, ShelfRefusal>,
) -> String {
    let mut spec = parsed(text);
    let edits = change(&mut spec, &ComponentPath("root".to_string())).expect("the edit is taken");
    assert!(!edits.is_empty(), "nothing changed:\n{text}");
    let mut saved = text.to_string();
    for edit in &edits {
        saved = write_chart_edit(&saved, edit).unwrap_or_else(|e| panic!("{edit:?}: {e}"));
    }
    let reopened = parsed(&saved);
    assert_eq!(
        plot_of(&reopened),
        plot_of(&spec),
        "the file reads back as another chart:\n{saved}"
    );
    saved
}

fn chart(attributes: &str, marks: &str) -> String {
    format!("data:\n  days: {{ file: days.csv }}\n  goals: {{ file: goals.csv }}\n{attributes}plot:\n{marks}")
}

#[test]
fn a_colour_that_names_the_groups_follows_them_to_a_new_column() {
    for (attributes, y, holds) in [
        ("", "{ avg: wind }", "avg: wind"),
        ("", "{ count: }", "count:"),
        // Two spellings the serialiser writes its own way.
        ("", "{ mean: wind }", "mean: wind"),
        ("colorScheme: meridian\n", "{ avg: wind }", "avg: wind"),
    ] {
        let text = chart(
            attributes,
            &format!(
                "- mark: barY\n  data: {{ from: days }}\n  x: weather\n  y: {y}\n  fill: weather\n"
            ),
        );
        let saved = after(&text, |spec, plot| {
            put_column_layer(
                spec,
                plot,
                0,
                PlotAxis::X,
                "month",
                &columns(),
                &RuleWritten::default(),
            )
        });
        assert!(saved.contains("x: month"), "{saved}");
        assert!(saved.contains("fill: month"), "{saved}");
        assert!(saved.contains(holds), "the summary went:\n{saved}");
    }
}

#[test]
fn a_summary_on_a_second_layer_leaves_the_axis_the_first_wrote() {
    let text = chart(
        "yTickFormat: '$,~f'\nyLabel: wind\nyDomain: [0, 40]\n",
        "- mark: dot\n  data: { from: days }\n  x: weather\n  y: wind\n- mark: barY\n  data: { from: goals }\n  x: weather\n  y: { avg: goal }\n",
    );
    let rule = RuleWritten {
        tick_format: Some("$,~f".to_string()),
        titles: vec!["wind".to_string()],
        log_x: false,
    };
    let count = Some(AggregateFunc::Count);
    let saved = after(&text, |spec, plot| {
        put_summary(spec, plot, 1, PlotAxis::Y, count, &rule, &[])
    });
    assert!(saved.contains("count: goal"), "{saved}");
    for kept in ["yTickFormat: '$,~f'", "yLabel: wind", "yDomain: [0, 40]"] {
        assert!(saved.contains(kept), "{kept} went:\n{saved}");
    }
    // The first layer's own count takes all three out.
    let saved = after(&text, |spec, plot| {
        put_summary(spec, plot, 0, PlotAxis::Y, count, &rule, &[])
    });
    for gone in ["yTickFormat", "yLabel", "yDomain"] {
        assert!(!saved.contains(gone), "{gone} stayed:\n{saved}");
    }
}

#[test]
fn a_count_gives_way_to_a_column_of_names_and_a_files_own_does_not_step() {
    let text = chart(
        "",
        "- mark: barY\n  data: { from: days }\n  x: weather\n  y: { count: wind }\n",
    );
    let put = |column: &'static str| {
        after(&text, |spec, plot| {
            put_column_layer(
                spec,
                plot,
                0,
                PlotAxis::Y,
                column,
                &columns(),
                &RuleWritten::default(),
            )
        })
    };
    assert!(put("goal").contains("count: goal"));
    let names = put("month");
    assert!(names.contains("y: month"), "{names}");

    let row = |y: &str| {
        let spec = parsed(&text.replace("{ count: wind }", y));
        let plot = plot_of(&spec);
        let channels = ShelfChannels::of_plot(plot).expect("channels");
        ChannelSettings::of_plot(&spec, plot, "root", &channels)
            .with_mark_layer(plot, 0, &ScaleSet::new())
            .with_columns_counted(plot, 0, &columns())
            .rows(ShelfChannel::Y)
            .iter()
            .find(|r| r.name == SUMMARY_ROW)
            .cloned()
            .expect("a summary row")
    };
    let of_numbers = row("{ count: wind }");
    assert!(of_numbers.steps(), "{:?}", of_numbers.reason);
    let of_names = row("{ count: month }");
    assert_eq!(of_names.value, "count");
    assert!(!of_names.steps(), "there is no average of a name");
    assert!(!of_names.set, "nor an average for reset to go back to");
}

/// A chart filtered to no rows draws no scales, so only the column's type says
/// that the axis holds names.
#[test]
fn an_undrawn_axis_of_names_has_no_summary_row_and_a_files_count_keeps_its_own() {
    let summary = |rows: &ChannelSettings, axis| {
        rows.rows(axis)
            .iter()
            .find(|r| r.name == SUMMARY_ROW)
            .cloned()
    };
    let row = |x: &str, y: &str, axis: ShelfChannel| {
        let spec = parsed(&chart(
            "",
            &format!("- mark: dot\n  data: {{ from: days }}\n  x: {x}\n  y: {y}\n"),
        ));
        let plot = plot_of(&spec);
        let channels = ShelfChannels::of_plot(plot).expect("channels");
        let undrawn = ChannelSettings::of_plot(&spec, plot, "root", &channels).with_mark_layer(
            plot,
            0,
            &ScaleSet::new(),
        );
        assert!(
            summary(&undrawn, axis).is_some(),
            "with no scale drawn, only the column's type can take the row away"
        );
        summary(&undrawn.with_columns_counted(plot, 0, &columns()), axis)
    };
    assert_eq!(row("weather", "wind", ShelfChannel::X), None);
    let numbers = row("weather", "wind", ShelfChannel::Y).expect("wind can be summarised");
    assert!(numbers.steps(), "{:?}", numbers.reason);
    // A column the profile does not hold may be numbers, so its row stays.
    assert!(row("weather", "unprofiled", ShelfChannel::Y).is_some());
    let counted = row("weather", "{ count: month }", ShelfChannel::Y).expect("the file's count");
    assert_eq!(counted.value, "count");
    assert!(counted
        .reason
        .is_some_and(|why| why.contains("can only be counted")));
}

#[test]
fn bars_put_the_range_set_for_a_dots_rows_back_to_auto() {
    let marks = "- mark: dot\n  data: { from: days }\n  x: weather\n  y: wind\n";
    let text = chart("yDomain: [20, 40]\n", marks);
    let saved = after(&text, |spec, plot| {
        put_mark(spec, plot, MarkKind::BarY, &columns())
    });
    assert!(saved.contains("avg: wind"), "{saved}");
    assert!(!saved.contains("yDomain"), "{saved}");
    // A mark that keeps its rows keeps the range.
    let saved = after(&text, |spec, plot| {
        put_mark(spec, plot, MarkKind::LineY, &columns())
    });
    assert!(saved.contains("yDomain: [20, 40]"), "{saved}");
}

#[test]
fn a_colour_that_names_another_column_stays_when_the_groups_change() {
    let text = chart(
        "colorDomain: [1, 50]\ncolorScale: log\n",
        "- mark: dot\n  data: { from: days }\n  x: weather\n  y: wind\n  fill: goal\n- mark: barY\n  data: { from: days }\n  x: weather\n  y: { avg: wind }\n  fill: weather\n",
    );
    let saved = after(&text, |spec, plot| {
        put_column_layer(
            spec,
            plot,
            1,
            PlotAxis::X,
            "month",
            &columns(),
            &RuleWritten::default(),
        )
    });
    // The bars are the second layer, and the dots keep the column they had.
    assert_eq!(saved.matches("x: month").count(), 1, "{saved}");
    assert!(
        saved.contains("fill: goal"),
        "the dot lost its colour:\n{saved}"
    );
    assert_eq!(saved.matches("fill: month").count(), 1, "{saved}");
    // The scale is of the goals the dot still paints by.
    for kept in ["colorDomain: [1, 50]", "colorScale: log"] {
        assert!(saved.contains(kept), "{kept} went:\n{saved}");
    }
}

#[test]
fn a_colour_scale_stays_when_the_groups_change_to_the_column_it_is_of() {
    let text = chart(
        "colorDomain: [1, 50]\ncolorScale: log\n",
        "- mark: dot\n  data: { from: days }\n  x: weather\n  y: wind\n  fill: goal\n- mark: barY\n  data: { from: days }\n  x: weather\n  y: { avg: wind }\n  fill: weather\n",
    );
    let saved = after(&text, |spec, plot| {
        put_column_layer(
            spec,
            plot,
            1,
            PlotAxis::X,
            "goal",
            &columns(),
            &RuleWritten::default(),
        )
    });
    // The bars' colour follows them to the goals the dot paints by already.
    assert_eq!(saved.matches("fill: goal").count(), 2, "{saved}");
    for kept in ["colorDomain: [1, 50]", "colorScale: log"] {
        assert!(saved.contains(kept), "{kept} went:\n{saved}");
    }
}

#[test]
fn a_stroke_that_names_the_groups_takes_their_colour_scale_with_it() {
    let text = chart(
        "colorDomain: [rain, sun]\n",
        "- mark: dot\n  data: { from: days }\n  x: weather\n  y: { avg: wind }\n  stroke: weather\n",
    );
    let saved = after(&text, |spec, plot| {
        put_column_layer(
            spec,
            plot,
            0,
            PlotAxis::X,
            "month",
            &columns(),
            &RuleWritten::default(),
        )
    });
    assert!(saved.contains("stroke: month"), "{saved}");
    assert!(!saved.contains("fill:"), "a fill was written:\n{saved}");
    assert!(
        !saved.contains("colorDomain"),
        "the months are held to the kinds of weather:\n{saved}"
    );
}

#[test]
fn a_colour_scale_the_plot_defaults_set_goes_and_the_chart_still_saves() {
    for key in ["fill", "stroke"] {
        let text = chart(
            "plotDefaults:\n  colorDomain: [1, 50]\n  colorScale: quantize\n  colorN: 4\n",
            &format!(
                "- mark: dot\n  data: {{ from: days }}\n  x: goal\n  y: {{ avg: wind }}\n  {key}: goal\n"
            ),
        );
        // `after` writes each edit to the text, as Save does, and reads it back.
        let saved = after(&text, |spec, plot| {
            put_column_layer(
                spec,
                plot,
                0,
                PlotAxis::X,
                "month",
                &columns(),
                &RuleWritten::default(),
            )
        });
        assert!(saved.contains(&format!("{key}: month")), "{saved}");
        let parsed = parse_spec(&saved, Format::Yaml).expect("the saved chart parses");
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        let (spec, plot) = (&parsed.spec, plot_of(&parsed.spec));
        assert_eq!(resolve_colour_domain(plot, &spec.params), None, "{saved}");
        assert!(
            !resolve_colour_scale_quantize(plot, &spec.params),
            "{saved}"
        );
        assert_eq!(resolve_colour_steps(plot, &spec.params), None, "{saved}");
    }
}

#[test]
fn a_colour_scale_chosen_over_the_plot_defaults_saves_and_holds() {
    let text = chart(
        "plotDefaults:\n  colorScale: quantize\n  colorN: 4\n",
        "- mark: dot\n  data: { from: days }\n  x: goal\n  y: wind\n  fill: goal\n",
    );
    for (write, log) in [
        (ColourScaleWrite::Linear, false),
        (ColourScaleWrite::Log, true),
    ] {
        // Once with the defaults in force, and once after a column of names has
        // put nulls over them.
        for by_names in [false, true] {
            let saved = after(&text, |spec, plot| {
                let mut edits = Vec::new();
                if by_names {
                    edits.extend(put_colour(spec, plot, "month", &columns())?);
                    edits.extend(put_colour(spec, plot, "wind", &columns())?);
                }
                edits.extend(put_colour_scale(spec, plot, &write)?);
                Ok(edits)
            });
            let spec = parsed(&saved);
            let plot = plot_of(&spec);
            assert!(
                !resolve_colour_scale_quantize(plot, &spec.params),
                "{saved}"
            );
            assert_eq!(resolve_colour_steps(plot, &spec.params), None, "{saved}");
            assert_eq!(resolve_colour_scale_log(plot, &spec.params), log, "{saved}");
        }
    }
}

#[test]
fn a_ramp_after_the_plot_defaults_own_range_went_names_its_scheme() {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = |v: f32| (v * 255.0).round() as u8;
    let pair: Vec<String> = own_diverging_range()
        .iter()
        .map(|c| format!("'#{:02x}{:02x}{:02x}'", byte(c[0]), byte(c[1]), byte(c[2])))
        .collect();
    let text = chart(
        &format!(
            "plotDefaults:\n  colorScale: diverging\n  colorRange: [{}]\n",
            pair.join(", ")
        ),
        "- mark: dot\n  data: { from: days }\n  x: goal\n  y: wind\n  fill: goal\n",
    );
    let saved = after(&text, |spec, plot| {
        let mut edits = put_colour(spec, plot, "month", &columns())?;
        edits.extend(put_colour(spec, plot, "wind", &columns())?);
        Ok(edits)
    });
    assert!(saved.contains("colorRange: null"), "{saved}");
    assert!(saved.contains("colorScheme: viridis"), "{saved}");
}

#[test]
fn a_plain_grey_mark_behind_the_groups_does_not_hold_their_colour_scale() {
    let text = chart(
        "colorDomain: [rain, sun]\n",
        "- mark: barY\n  data: { from: days }\n  x: weather\n  y: { avg: wind }\n  fill: '#b7b3ae'\n- mark: barY\n  data: { from: days, filterBy: $sel }\n  x: weather\n  y: { avg: wind }\n  fill: weather\n",
    )
    .replacen("plot:", "params:\n  sel: { select: crossfilter }\nplot:", 1);
    let saved = after(&text, |spec, plot| {
        put_column_layer(
            spec,
            plot,
            0,
            PlotAxis::X,
            "month",
            &columns(),
            &RuleWritten::default(),
        )
    });
    assert!(saved.contains("fill: '#b7b3ae'"), "{saved}");
    assert!(saved.contains("fill: month"), "{saved}");
    assert!(
        !saved.contains("colorDomain"),
        "the months are held to the kinds of weather:\n{saved}"
    );
}

#[test]
fn bars_split_by_a_colour_start_on_their_rows_with_the_bars_behind_them() {
    let pair = |fill: &str| {
        chart(
            "",
            &format!(
                "- mark: dot\n  data: {{ from: days }}\n  x: weather\n  y: wind\n  fill: '#b7b3ae'\n- mark: dot\n  data: {{ from: days, filterBy: $sel }}\n  x: weather\n  y: wind\n  fill: {fill}\n"
            ),
        )
        .replacen("plot:", "params:\n  sel: { select: crossfilter }\nplot:", 1)
    };
    let bars = |text: &str| {
        after(text, |spec, plot| {
            put_mark(spec, plot, MarkKind::BarY, &columns())
        })
    };
    let split = bars(&pair("month"));
    assert!(
        !split.contains("avg:"),
        "half the bars are averages:\n{split}"
    );
    let whole = bars(&pair("steelblue"));
    assert_eq!(whole.matches("avg: wind").count(), 2, "{whole}");
}

/// What the window says its last kept shelf edit was.
fn last_edit(win: &Window) -> String {
    let said = win.app.chart_doc().last_shelf_edit();
    said.expect("an edit was kept").to_string()
}

/// Set y's range to 0 to 9, typed into its row by key.
fn set_y_range(win: &mut Window) {
    open_summary(win);
    for _ in 0..12 {
        let list = win.app.protocol_model().column_list().expect("y's list");
        if list.setting_cursor().map(|r| r.name) == Some(RANGE_ROW) {
            break;
        }
        win.press("j");
    }
    win.press("enter");
    win.type_text("0");
    win.press("enter");
    win.type_text("9");
    win.press("enter");
    win.settle();
    close_list(win);
    let ranged = last_edit(win);
    assert!(
        ranged.contains("0 \u{2013} 9"),
        "no range was set: {ranged}"
    );
}

#[test]
fn a_column_that_ends_the_other_axis_summary_says_whose_range_went() {
    let mut win = weather_bars("sumrange");
    set_y_range(&mut win);

    // Bars by wind draw no average of wind, so y goes back to its rows.
    put(&mut win, "x", "wind");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind");
    let said = last_edit(&win);
    assert!(
        said.ends_with(", and the y range 0 \u{2013} 9 \u{2192} auto"),
        "the edit said {said}"
    );
}

#[test]
fn a_mark_that_starts_a_summary_says_whose_range_went() {
    let mut win = new_chart("markrange");
    put(&mut win, "m", "dot");
    set_y_range(&mut win);

    // A dot and a line both draw the rows, so the range stands and goes unnamed.
    put(&mut win, "m", "line");
    let said = last_edit(&win);
    assert!(!said.contains("range"), "the edit said {said}");

    put(&mut win, "m", "barY");
    assert_eq!(cell(&win, ShelfChannel::Y), "wind, average");
    let said = last_edit(&win);
    assert!(
        said.ends_with(", and the y range 0 \u{2013} 9 \u{2192} auto"),
        "the edit said {said}"
    );
}

#[test]
fn the_cell_says_the_summary_of_bars_drawn_over_a_ghost_in_another_mark() {
    let text = chart(
        "",
        "- mark: dot\n  data: { from: days }\n  x: weather\n  y: wind\n  fill: '#b7b3ae'\n- mark: barY\n  data: { from: days, filterBy: $sel }\n  x: weather\n  y: { avg: wind }\n",
    )
    .replacen("plot:", "params:\n  sel: { select: crossfilter }\nplot:", 1);
    let second = "- mark: line\n  data: { from: goals }\n  x: weather\n  y: goal\n";
    for text in [text.clone(), format!("{text}{second}")] {
        let spec = parsed(&text);
        let channels = ShelfChannels::of_plot(plot_of(&spec)).expect("channels");
        assert_eq!(channels.says(ShelfChannel::Mark).0, "barY");
        assert_eq!(channels.says(ShelfChannel::Y).0, "wind, average");
        assert_eq!(channels.says(ShelfChannel::X).0, "weather");
    }
}

#[test]
fn a_bar_that_lost_its_summary_to_a_column_starts_on_the_average_again() {
    let on = |text: &str, axis: PlotAxis, column: &'static str| {
        after(text, |spec, plot| {
            put_column_layer(
                spec,
                plot,
                0,
                axis,
                column,
                &columns(),
                &RuleWritten::default(),
            )
        })
    };
    let bars = |y: &str| {
        chart(
            "",
            &format!("- mark: barY\n  data: {{ from: days }}\n  x: weather\n  y: {y}\n"),
        )
    };
    // A column of names has no average; the number after it has.
    let names = on(&bars("{ avg: wind }"), PlotAxis::Y, "month");
    assert!(names.contains("y: month"), "{names}");
    let number = on(&names, PlotAxis::Y, "goal");
    assert!(number.contains("y: { avg: goal }"), "{number}");
    // Nor has the column the groups are of.
    let same = on(&bars("{ avg: wind }"), PlotAxis::X, "wind");
    assert!(same.contains("y: wind"), "{same}");
    let apart = on(&same, PlotAxis::X, "month");
    assert!(apart.contains("y: { avg: wind }"), "{apart}");
    // Rows that were chosen stay.
    let rows = on(&bars("wind"), PlotAxis::Y, "goal");
    assert!(rows.contains("y: goal"), "{rows}");
}

#[test]
fn a_line_draws_a_summary_on_y_and_a_line_x_on_x() {
    let drawn = |mark: &str, axis: PlotAxis| {
        let spec = parsed(&chart(
            "",
            &format!("- mark: {mark}\n  data: {{ from: days }}\n  x: wind\n  y: goal\n"),
        ));
        brightfield_shell::shelf_edit::axis_summary(plot_of(&spec), 0, axis).is_some()
    };
    // `line` joins its points in x order, so a figure on x would be joined by size.
    assert!(drawn("line", PlotAxis::Y) && !drawn("line", PlotAxis::X));
    assert!(drawn("lineX", PlotAxis::X) && !drawn("lineX", PlotAxis::Y));
    assert!(drawn("dot", PlotAxis::X) && drawn("dot", PlotAxis::Y));
}

#[test]
fn a_range_the_plot_defaults_set_is_named_when_a_row_puts_it_back_to_auto() {
    let spec = "\
plotDefaults: { yDomain: [1, 50] }
data:
  t:
    - { cat: A, val: 15 }
    - { cat: B, val: 25 }
plot:
  - mark: dot
    data: { from: t }
    x: cat
    y: val
";
    for (row, word) in [(SCALE_ROW, "log"), (SUMMARY_ROW, "average")] {
        let dir = std::env::temp_dir().join(format!("bf-sumdefaults-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder for the chart");
        let path = dir.join("chart.yaml");
        std::fs::write(&path, spec).expect("the chart is written");
        let boot = Boot::open(path.to_str().expect("utf-8"), Flow::default(), None)
            .expect("the chart opens");
        let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
        let _ = std::fs::remove_dir_all(&dir);
        let doc = app.chart_doc_mut();
        let edit = |row, value| RowEdit {
            channel: ShelfChannel::Y,
            row,
            value,
        };
        assert!(doc.set_axis_row(0, &edit(row, SettingValue::Word(word.to_string()))));
        let said = doc.last_shelf_edit().expect("an edit was kept");
        assert!(
            said.ends_with(", and its range 1 \u{2013} 50 \u{2192} auto"),
            "the {row} edit said {said}"
        );

        // With the range at auto already, the next edit has none to name.
        assert!(doc.set_axis_row(0, &edit(row, SettingValue::Auto)));
        let said = doc.last_shelf_edit().expect("an edit was kept");
        assert!(!said.contains("range"), "the {row} edit said {said}");
    }
}

#[test]
fn shelf_does_not_step_a_count_of_a_grouped_column_into_a_non_count_summary() {
    for mark in [
        "- mark: dot\n  data: { from: days }\n  x: wind\n  y: { count: wind }\n",
        "- mark: dot\n  data: { from: days }\n  x: weather\n  y: { count: wind }\n  fx: wind\n",
    ] {
        let mut spec = parsed(&chart("", mark));
        assert!(
            brightfield_shell::shelf_edit::axis_summary(plot_of(&spec), 0, PlotAxis::Y).is_none(),
            "a summary row on a grouped column could step count into a colliding summary: {mark}"
        );
        let edits = put_summary(
            &mut spec,
            &ComponentPath("root".to_string()),
            0,
            PlotAxis::Y,
            Some(AggregateFunc::Sum),
            &RuleWritten::default(),
            &[],
        )
        .expect("put_summary succeeds with no edits");
        assert!(edits.is_empty(), "{mark}: {edits:?}");
    }
}

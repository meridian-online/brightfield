//! **Setting a chart's `xTickFormat` or `yTickFormat` offers to keep that format as its column's
//! preference**, so the grid, the tooltip, the Columns tab, the inspector and generated tiles
//! follow it without discarding unsaved chart edits.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use brightfield_render::scale::{Scale, ScaleSet};
use brightfield_shell::app::CHART;
use brightfield_shell::column_format::FormatKind;
use brightfield_shell::column_record;
use brightfield_shell::data_file::{self, OpenOptions};
use brightfield_shell::design::{self, Mode};
use brightfield_shell::shelf::{
    Binding, ChannelSettings, ColumnList, ColumnListRequest, FormatPreferenceOffer, ListColumn,
    ListDrawn, ListReport, ListTab, SettingRow, ShelfChannels, AUTO, FORMAT_ROW,
};
use brightfield_shell::startup::default_layout;
use brightfield_shell::text_ink;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::edit::plot_at_path;
use brightfield_spec::parse::{parse_spec, Format};
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::PaneKey;

use crate::support::harness::key_down as key_event;
use crate::support::operations::{self, OpWindow};

const SAMPLE: &str = "california_housing_sample.csv";
const INCOME: &str = "median_income";

const SOURCE: &str = "data:\n  t:\n    - { a: 1, b: 2 }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\nwidth: 600\nheight: 300\n";

fn channels() -> ShelfChannels {
    ShelfChannels {
        mark: "dot".to_string(),
        x: Binding::Column("a".to_string()),
        y: Binding::Column("b".to_string()),
        colour: Binding::Unset,
        own: None,
    }
}

fn format_row_with(
    attrs: &str,
    rule: Option<&str>,
    x_offer: Option<(&str, FormatKind, Option<&str>)>,
    y_offer: Option<(&str, FormatKind, Option<&str>)>,
    channel: ShelfChannel,
) -> SettingRow {
    let spec = parse_spec(&format!("{SOURCE}{attrs}\n"), Format::Yaml)
        .expect("spec parses")
        .spec;
    let plot = plot_at_path(&spec, "root").expect("root is plot");
    ChannelSettings::of_plot(&spec, plot, "root", &channels())
        .with_rule_formats(rule, rule)
        .with_preference_offers(x_offer, y_offer)
        .rows(channel)
        .iter()
        .find(|row| row.name == FORMAT_ROW)
        .expect("axis has a format row")
        .clone()
}

#[test]
fn with_preference_offers_gates_on_specifier_rule_current_prefer_and_kind() {
    // Offers when specifier is valid and differs from rule and current preference.
    let row = format_row_with(
        "xTickFormat: ',.2f'",
        Some(",~f"),
        Some(("revenue", FormatKind::Number, None)),
        None,
        ShelfChannel::X,
    );
    assert_eq!(
        row.format.as_ref().and_then(|f| f.prefer_offer.clone()),
        Some(FormatPreferenceOffer {
            column: "revenue".to_string(),
            kind: FormatKind::Number,
            specifier: ",.2f".to_string(),
        })
    );

    // Works for yTickFormat and date columns too.
    let y_row = format_row_with(
        "yTickFormat: '%d %b %Y'",
        Some("%Y-%m-%d"),
        None,
        Some(("opened_on", FormatKind::Date, None)),
        ShelfChannel::Y,
    );
    assert_eq!(
        y_row.format.as_ref().and_then(|f| f.prefer_offer.clone()),
        Some(FormatPreferenceOffer {
            column: "opened_on".to_string(),
            kind: FormatKind::Date,
            specifier: "%d %b %Y".to_string(),
        })
    );

    // No offer on default (no specifier).
    let unset = format_row_with(
        "",
        Some(",~f"),
        Some(("revenue", FormatKind::Number, None)),
        None,
        ShelfChannel::X,
    );
    assert_eq!(unset.format.and_then(|f| f.prefer_offer), None);

    // No offer when specifier equals the rule (auto).
    let auto_row = format_row_with(
        "xTickFormat: ',~f'",
        Some(",~f"),
        Some(("revenue", FormatKind::Number, None)),
        None,
        ShelfChannel::X,
    );
    assert_eq!(auto_row.value, AUTO);
    assert_eq!(auto_row.format.and_then(|f| f.prefer_offer), None);

    // No offer when specifier already equals the column's recorded preference (even when
    // the rule stripped `$` on a non-`$` money column).
    let already_preferred = format_row_with(
        "xTickFormat: '$,f'",
        Some(",f"),
        Some(("revenue", FormatKind::Number, Some("$,f"))),
        None,
        ShelfChannel::X,
    );
    assert_eq!(already_preferred.format.and_then(|f| f.prefer_offer), None);

    // No offer on a crossed format (date specifier on a number column or number on date).
    let crossed_num = format_row_with(
        "xTickFormat: '%Y-%m-%d'",
        None,
        Some(("revenue", FormatKind::Number, None)),
        None,
        ShelfChannel::X,
    );
    assert_eq!(crossed_num.format.and_then(|f| f.prefer_offer), None);

    let crossed_date = format_row_with(
        "xTickFormat: ',.2f'",
        None,
        Some(("opened_on", FormatKind::Date, None)),
        None,
        ShelfChannel::X,
    );
    assert_eq!(crossed_date.format.and_then(|f| f.prefer_offer), None);

    // No offer for an unknown d3 type letter or an empty specifier.
    let unknown_type = format_row_with(
        "xTickFormat: '.2q'",
        None,
        Some(("revenue", FormatKind::Number, None)),
        None,
        ShelfChannel::X,
    );
    assert_eq!(unknown_type.format.and_then(|f| f.prefer_offer), None);

    let empty_spec = format_row_with(
        "xTickFormat: ''",
        None,
        Some(("revenue", FormatKind::Number, None)),
        None,
        ShelfChannel::X,
    );
    assert_eq!(empty_spec.format.and_then(|f| f.prefer_offer), None);
}

/// Draw `list` in a headless context at `width` and return `(drawn, collisions)`.
fn draw_list(
    ctx: &egui::Context,
    list: &mut ColumnList,
    width: f32,
    events: Vec<egui::Event>,
) -> (ListDrawn, Vec<text_ink::TextCollision>) {
    let drawn: Rc<RefCell<Option<ListDrawn>>> = Rc::new(RefCell::new(None));
    let drawn_ref = Rc::clone(&drawn);
    let collisions: Rc<RefCell<Vec<text_ink::TextCollision>>> = Rc::new(RefCell::new(Vec::new()));
    let collisions_ref = Rc::clone(&collisions);
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, 420.0),
        )),
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| {
        design::apply(ui.ctx(), Mode::Light);
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 420.0),
            )),
            |ui| {
                let d = list.show(ui, Mode::Light);
                *drawn_ref.borrow_mut() = Some(d);
            },
        );
        let texts = text_ink::frame_text(ui.ctx());
        *collisions_ref.borrow_mut() = text_ink::collisions(&texts);
    });
    let frame = drawn.borrow_mut().take().expect("list drew");
    let colls = std::mem::take(&mut *collisions.borrow_mut());
    (frame, colls)
}

fn list_with_offer(column: &str, attrs: &str) -> ColumnList {
    let spec = parse_spec(&format!("{SOURCE}{attrs}\n"), Format::Yaml)
        .expect("spec parses")
        .spec;
    let plot = plot_at_path(&spec, "root").expect("root is plot");
    let mut scales = ScaleSet::new();
    scales.insert(
        brightfield_render::channel::Channel::X,
        Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: 0.0,
            range_end: 500.0,
            tuning: Default::default(),
        },
    );
    let settings = ChannelSettings::of_plot_drawn(&spec, plot, "root", &channels(), &scales)
        .with_preference_offers(Some((column, FormatKind::Number, None)), None);
    let mut list = ColumnList::new(ColumnListRequest {
        tile: "hero".to_string(),
        channel: ShelfChannel::X,
        channels: channels(),
        columns: vec![ListColumn {
            name: column.to_string(),
            kind: "DOUBLE".to_string(),
            moments: None,
        }],
    });
    list.set_settings(settings);
    list.feed_events(&[key_event(egui::Key::Tab)]);
    while list.setting_cursor().map(|r| r.name) != Some(FORMAT_ROW) {
        list.feed_events(&[key_event(egui::Key::J), egui::Event::Text("j".to_string())]);
    }
    list
}

#[test]
fn clicking_the_offer_emits_prefer_format_without_stepping_and_fits_at_narrow_width() {
    let ctx = egui::Context::default();
    let mut list = list_with_offer("very_long_column_name_from_export", "xTickFormat: ',.2f'");

    // Narrow 160 pt rail: elides cleanly with zero text collisions.
    let (narrow, narrow_colls) = draw_list(&ctx, &mut list, 160.0, Vec::new());
    assert!(
        narrow_colls.is_empty(),
        "narrow rail has no text collisions: {narrow_colls:?}"
    );
    let format_row = narrow
        .settings
        .iter()
        .find(|r| r.name == FORMAT_ROW)
        .expect("format row drawn");
    let prefer_rect = format_row
        .prefer_rect
        .expect("preference offer is drawn beneath the format row");
    assert!(
        prefer_rect.top() > format_row.value_rect.bottom(),
        "offer stands beneath the value line"
    );
    assert!(
        prefer_rect.right() <= format_row.rect.right(),
        "offer stays within the narrow rail width"
    );

    // Click the offer: emits PreferFormat and does not step or reset the row.
    let at = prefer_rect.center();
    let click = vec![
        egui::Event::PointerMoved(at),
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ];
    let (after_click, _) = draw_list(&ctx, &mut list, 160.0, click);
    assert_eq!(
        after_click.reports,
        [ListReport::PreferFormat(FormatPreferenceOffer {
            column: "very_long_column_name_from_export".to_string(),
            kind: FormatKind::Number,
            specifier: ",.2f".to_string(),
        })],
        "clicking the offer emits only PreferFormat"
    );

    // Opening the custom field hides the offer until the field closes.
    list.feed_events(&[key_event(egui::Key::Enter)]);
    assert!(list.field().is_some());
    let (open_field, _) = draw_list(&ctx, &mut list, 240.0, Vec::new());
    let open_row = open_field
        .settings
        .iter()
        .find(|r| r.name == FORMAT_ROW)
        .expect("format row drawn");
    assert_eq!(
        open_row.prefer_rect, None,
        "offer is hidden while the custom field is open"
    );
}

// ---------------------------------------------------------------------------
// Real window end-to-end tests.
// ---------------------------------------------------------------------------

fn grid_copy(win: &OpWindow) -> PathBuf {
    let grid = win
        .app
        .own_protocol()
        .expect("window holds own Protocol")
        .dir
        .join(".grid");
    std::fs::read_dir(&grid)
        .expect("Protocol has .grid")
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "parquet"))
        .expect("grid copy is Parquet")
}

/// Show Chart view, focus the chart pane, put `column` on `channel` (if `Some`), and open
/// `channel`'s settings tab with the cursor on `FORMAT_ROW`.
fn open_axis_format_row(win: &mut OpWindow, channel: ShelfChannel, put_column: Option<&str>) {
    if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        win.app.open_queue().ask_verb("show-chart");
        win.settle();
    }
    assert!(win.app.focus_pane(PaneKey::new(CHART)));
    win.settle();
    let ch_key = match channel {
        ShelfChannel::X => (egui::Key::X, "x"),
        ShelfChannel::Y => (egui::Key::Y, "y"),
        _ => panic!("expected X or Y"),
    };
    win.run(vec![
        key_event(egui::Key::E),
        egui::Event::Text("e".to_string()),
    ]);
    win.run(Vec::new());
    win.run(vec![
        key_event(ch_key.0),
        egui::Event::Text(ch_key.1.to_string()),
    ]);
    win.run(Vec::new());
    if let Some(col) = put_column {
        for (key, letter) in [(egui::Key::K, "k"), (egui::Key::J, "j")] {
            for _ in 0..20 {
                if win
                    .app
                    .protocol_model()
                    .column_list()
                    .and_then(|l| l.cursor().map(str::to_owned))
                    .as_deref()
                    == Some(col)
                {
                    break;
                }
                win.run(vec![key_event(key), egui::Event::Text(letter.to_string())]);
                win.run(Vec::new());
            }
        }
        assert_eq!(
            win.app
                .protocol_model()
                .column_list()
                .and_then(|l| l.cursor().map(str::to_owned))
                .as_deref(),
            Some(col),
            "cursor reached {col}"
        );
        win.run(vec![key_event(egui::Key::Enter)]);
        win.settle();
        win.run(vec![
            key_event(ch_key.0),
            egui::Event::Text(ch_key.1.to_string()),
        ]);
        win.run(Vec::new());
    }
    win.run(vec![key_event(egui::Key::Tab)]);
    win.settle();
    assert_eq!(
        win.app.protocol_model().column_list().map(ColumnList::tab),
        Some(ListTab::Settings)
    );
    while win
        .app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor().map(|r| r.name))
        != Some(FORMAT_ROW)
    {
        let was = win
            .app
            .protocol_model()
            .column_list()
            .and_then(|l| l.setting_cursor().map(|r| r.name));
        win.run(vec![
            key_event(egui::Key::J),
            egui::Event::Text("j".to_string()),
        ]);
        win.run(Vec::new());
        assert_ne!(
            win.app
                .protocol_model()
                .column_list()
                .and_then(|l| l.setting_cursor().map(|r| r.name)),
            was,
            "`j` stopped before format row"
        );
    }
}

fn current_format_row(win: &OpWindow) -> SettingRow {
    win.app
        .protocol_model()
        .column_list()
        .expect("list open")
        .setting_cursor()
        .expect("cursor on format row")
        .clone()
}

fn click_prefer_offer(win: &mut OpWindow) {
    let rect = win
        .app
        .shelf_card_drawn()
        .expect("shelf card drawn")
        .list
        .settings
        .iter()
        .find(|r| r.name == FORMAT_ROW)
        .and_then(|r| r.prefer_rect)
        .expect("format preference offer is drawn");
    win.click(rect.center());
    win.settle();
}

#[test]
fn stepping_and_typing_x_axis_format_offers_and_keeps_column_preference_without_dropping_edits() {
    let mut win = OpWindow::on_own_protocol(SAMPLE);
    open_axis_format_row(&mut win, ShelfChannel::X, Some(INCOME));

    // At default (unset), no offer is shown.
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        None
    );

    // Step `l` twice to `short` (~s).
    for _ in 0..2 {
        win.run(vec![
            key_event(egui::Key::L),
            egui::Event::Text("l".to_string()),
        ]);
        win.settle();
    }
    let row = current_format_row(&win);
    assert_eq!(row.value, "short");
    assert_eq!(
        row.format.as_ref().and_then(|f| f.prefer_offer.clone()),
        Some(FormatPreferenceOffer {
            column: INCOME.to_string(),
            kind: FormatKind::Number,
            specifier: "~s".to_string(),
        })
    );
    assert!(
        win.app.has_unsaved_work(),
        "editing the shelf marks the chart unsaved"
    );

    // Click "Use as median_income's format".
    click_prefer_offer(&mut win);

    // Unsaved chart edits survive untouched.
    assert!(
        win.app.has_unsaved_work(),
        "keeping the preference does not discard unsaved chart edits"
    );
    // Record on disk holds the preference.
    let copy = grid_copy(&win);
    assert_eq!(
        data_file::preference_of(&copy, INCOME)
            .number_format
            .as_deref(),
        Some("~s")
    );
    // In-memory column facts (grid, Columns tab, tooltip) follow immediately.
    let facts = win
        .app
        .chart_doc()
        .column_facts()
        .get(INCOME)
        .cloned()
        .expect("median_income facts");
    assert_eq!(facts.representation.cell_format.as_deref(), Some("~s"));
    assert_eq!(facts.representation.compact_format.as_deref(), Some("~s"));
    assert_eq!(facts.representation.tick_format.as_deref(), Some("~s"));
    // Shelf format row now reads `auto` and drops the offer.
    let after = current_format_row(&win);
    assert_eq!(after.value, AUTO);
    assert_eq!(after.format.and_then(|f| f.prefer_offer), None);

    // Now type a custom format `$,.2f` and accept its offer too.
    win.run(vec![key_event(egui::Key::Enter)]);
    win.run(Vec::new());
    win.run(vec![egui::Event::Text("$,.2f".to_string())]);
    win.run(Vec::new());
    win.run(vec![key_event(egui::Key::Enter)]);
    win.settle();
    let custom = current_format_row(&win);
    assert_eq!(custom.value, "custom");
    assert_eq!(
        custom.format.as_ref().and_then(|f| f.prefer_offer.clone()),
        Some(FormatPreferenceOffer {
            column: INCOME.to_string(),
            kind: FormatKind::Number,
            specifier: "$,.2f".to_string(),
        })
    );
    click_prefer_offer(&mut win);
    assert_eq!(
        data_file::preference_of(&copy, INCOME)
            .number_format
            .as_deref(),
        Some("$,.2f")
    );
    assert_eq!(
        win.app
            .chart_doc()
            .column_facts()
            .get(INCOME)
            .and_then(|f| f.representation.cell_format.as_deref()),
        Some("$,.2f")
    );
    assert_eq!(current_format_row(&win).value, AUTO);
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        None
    );

    // The inspector's Column section drop-down reflects the new preference.
    win.app.chart_doc_mut().select_column(INCOME);
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.settle();
    let checked = win
        .app
        .inspector_format()
        .get()
        .expect("inspector drop-down offered")
        .choices
        .into_iter()
        .find(|c| c.current)
        .expect("one choice checked");
    assert_eq!(checked.format.as_deref(), Some("$,.2f"));

    // Reopening the Protocol's grid copy generates its tile with `$,.2f`.
    let reopened = data_file::open(&copy.to_string_lossy()).expect("reopen grid copy");
    let spec = reopened.dashboard.to_spec();
    assert!(
        spec.contains("$,.2f"),
        "reopened generated dashboard uses the recorded preference:\n{spec}"
    );
}

#[test]
fn y_axis_count_offers_nothing_while_y_axis_column_offers_and_keeps_preference() {
    // 1. Histogram count axis (a two-column numeric CSV opens on a histogram with `{ count: }` on y).
    let mut hist = OpWindow::on_inline_csv_prepared(
        "sales.csv",
        "revenue,share\n100,0.2\n200,0.4\n300,0.6\n",
        |_| {},
    );
    open_axis_format_row(&mut hist, ShelfChannel::Y, None);
    hist.run(vec![
        key_event(egui::Key::L),
        egui::Event::Text("l".to_string()),
    ]);
    hist.settle();
    assert_eq!(current_format_row(&hist).value, "number");
    assert_eq!(
        current_format_row(&hist)
            .format
            .and_then(|f| f.prefer_offer),
        None,
        "count axis must not offer to become a column preference"
    );

    // 2. Numeric column on y offers and keeps the column's preference.
    let mut win = OpWindow::on_own_protocol(SAMPLE);
    open_axis_format_row(&mut win, ShelfChannel::Y, Some(INCOME));
    win.run(vec![
        key_event(egui::Key::L),
        egui::Event::Text("l".to_string()),
    ]);
    win.settle();
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        Some(FormatPreferenceOffer {
            column: INCOME.to_string(),
            kind: FormatKind::Number,
            specifier: ",f".to_string(),
        })
    );
    click_prefer_offer(&mut win);
    assert_eq!(
        data_file::preference_of(&grid_copy(&win), INCOME)
            .number_format
            .as_deref(),
        Some(",f")
    );
}

#[test]
fn a_saved_chart_offers_axis_format_preference_without_replacing_the_chart() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    // Save the dashboard so spec_path sits under dashboards/.
    win.key_with(
        egui::Key::S,
        egui::Modifiers {
            command: true,
            mac_cmd: cfg!(target_os = "macos"),
            ctrl: !cfg!(target_os = "macos"),
            ..Default::default()
        },
    );
    let saved_spec = win.app.chart_doc().spec_path.clone();
    assert!(saved_spec.is_some());

    open_axis_format_row(&mut win, ShelfChannel::X, Some(INCOME));
    win.run(vec![
        key_event(egui::Key::L),
        egui::Event::Text("l".to_string()),
    ]);
    win.settle();
    assert!(
        current_format_row(&win)
            .format
            .and_then(|f| f.prefer_offer)
            .is_some(),
        "saved chart offers to keep its axis format as the column's preference"
    );
    click_prefer_offer(&mut win);
    assert_eq!(
        win.app.chart_doc().spec_path,
        saved_spec,
        "saved chart stays open"
    );
    assert_eq!(
        win.app
            .chart_doc()
            .column_facts()
            .get(INCOME)
            .and_then(|f| f.representation.cell_format.as_deref()),
        Some(",f")
    );
}

#[test]
fn a_later_steps_table_offers_no_axis_format_preference() {
    let mut win = OpWindow::on_copy_prepared(SAMPLE, |dir| {
        let opened = data_file::open(&dir.join(SAMPLE).to_string_lossy()).expect("sample opens");
        opened.protocol.save_to(dir).expect("Protocol saves");
        brightfield_shell::operation::record(
            &operations::runner(),
            dir,
            "limit-rows",
            "california_housing_sample",
            "top",
            &[("count", "10")],
        )
        .expect("arc records top");
    });
    win.run_to_end();
    win.show_grid_of("top");
    win.app.open_queue().ask_verb("new-chart");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while win.app.four_square_cell_rect(0).is_none() || win.app.four_square_pending() {
        assert!(
            std::time::Instant::now() < deadline,
            "four-square did not finish composing over top"
        );
        win.run(Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let first_card = win
        .app
        .four_square_cell_rect(0)
        .expect("four-square cell drawn");
    win.click(first_card.center());
    win.settle();
    open_axis_format_row(&mut win, ShelfChannel::X, Some(INCOME));
    win.run(vec![
        key_event(egui::Key::L),
        egui::Event::Text("l".to_string()),
    ]);
    win.settle();
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        None,
        "a derived step table has no lasting column record"
    );
}

#[test]
fn pound_money_column_keeping_currency_preset_clears_offer_and_preserves_pound_symbol() {
    let dir = tempfile::Builder::new()
        .prefix("bf-axis-prefer-gbp-")
        .tempdir()
        .expect("temp dir");
    let path = dir.path().join("gbp.csv");
    std::fs::write(
        &path,
        "revenue,share\n\"£2,412,345,000.00\",45%\n\"£500,000,000.00\",10%\n\"£3,100,000,000.00\",80%\n",
    )
    .expect("write csv");
    let mut record = column_record::SourceRecord::default();
    record.fields.insert(
        "revenue".to_string(),
        column_record::FieldRecord {
            label: Some("finance.currency.amount".to_string()),
            nominated: true,
            ..column_record::FieldRecord::default()
        },
    );
    let package = column_record::flat_record_path(&path).expect("record path");
    column_record::write_record(&package, data_file::SOURCE, &record).expect("write record");

    let boot = Boot::data_file_with(
        &path.to_string_lossy(),
        &OpenOptions {
            type_source: None,
            ..OpenOptions::default()
        },
    )
    .expect("file opens");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    app.set_history(Some(brightfield_protocol::HistoryStore::At(
        dir.path().join("history"),
    )));
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let time = std::cell::Cell::new(0.0_f64);
    let run = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let now = time.get() + 0.5;
        time.set(now);
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(now),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };
    for _ in 0..3 {
        run(&mut app, Vec::new());
    }
    if app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        app.open_queue().ask_verb("show-chart");
        for _ in 0..3 {
            run(&mut app, Vec::new());
        }
    }
    assert!(app.focus_pane(PaneKey::new(CHART)));
    for _ in 0..2 {
        run(&mut app, Vec::new());
    }
    for (key, letter) in [
        (egui::Key::E, "e"),
        (egui::Key::X, "x"),
        (egui::Key::Tab, ""),
    ] {
        let mut ev = vec![key_event(key)];
        if !letter.is_empty() {
            ev.push(egui::Event::Text(letter.to_string()));
        }
        run(&mut app, ev);
        run(&mut app, Vec::new());
    }
    while app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor().map(|r| r.name))
        != Some(FORMAT_ROW)
    {
        run(
            &mut app,
            vec![key_event(egui::Key::J), egui::Event::Text("j".to_string())],
        );
        run(&mut app, Vec::new());
    }
    // Step from auto -> number -> short -> percent -> currency (`$,f`).
    for _ in 0..4 {
        run(
            &mut app,
            vec![key_event(egui::Key::L), egui::Event::Text("l".to_string())],
        );
        run(&mut app, Vec::new());
    }
    let before = app
        .protocol_model()
        .column_list()
        .expect("list open")
        .setting_cursor()
        .expect("format row")
        .clone();
    assert_eq!(before.value, "currency");
    assert_eq!(
        before.format.and_then(|f| f.prefer_offer),
        Some(FormatPreferenceOffer {
            column: "revenue".to_string(),
            kind: FormatKind::Number,
            specifier: "$,f".to_string(),
        })
    );
    let offer_rect = app
        .shelf_card_drawn()
        .expect("card drawn")
        .list
        .settings
        .iter()
        .find(|r| r.name == FORMAT_ROW)
        .and_then(|r| r.prefer_rect)
        .expect("offer drawn");
    let at = offer_rect.center();
    run(
        &mut app,
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    for _ in 0..3 {
        run(&mut app, Vec::new());
    }

    assert_eq!(
        data_file::preference_of(&path, "revenue")
            .number_format
            .as_deref(),
        Some("$,f")
    );
    let rep = app
        .chart_doc()
        .column_facts()
        .get("revenue")
        .expect("revenue facts")
        .representation
        .clone();
    assert_eq!(rep.symbol.as_deref(), Some("£"));
    assert_eq!(rep.cell_format.as_deref(), Some(",f"));
    assert_eq!(rep.tick_format.as_deref(), Some(",f"));
    let after = app
        .protocol_model()
        .column_list()
        .expect("list open")
        .setting_cursor()
        .expect("format row")
        .clone();
    assert_eq!(
        after.format.and_then(|f| f.prefer_offer),
        None,
        "offer clears once $,f is recorded, even when rule stripped $"
    );

    // The live scaled histogram still remembers its original generated scale for bin tooltips
    // and its original generated `revenue (£bn)` title when the x column is swapped to `share`.
    assert_eq!(
        app.chart_doc()
            .live_spec()
            .and_then(|s| plot_at_path(s, &app.chart_doc().composed.plots[0].path))
            .and_then(|p| p.attributes.get("xLabel")),
        Some(&brightfield_spec::ast::SpecValue::String(
            "revenue (£bn)".to_string()
        )),
        "generated scaled histogram starts with xLabel: revenue (£bn)"
    );
    // Hover over the bin containing £2,412,345,000 (2.412 bn, count 1) of the still-live scaled
    // histogram: tooltip keeps £ and bn. Close the shelf card first so pointer hover lands on plot.
    run(&mut app, vec![key_event(egui::Key::Escape)]);
    run(&mut app, Vec::new());
    run(&mut app, vec![key_event(egui::Key::Escape)]);
    run(&mut app, Vec::new());
    assert!(
        app.shelf_card_drawn().is_none(),
        "shelf card closed before hovering histogram bin"
    );
    let bar = {
        let rect = app.composed_plot_rects()[0];
        let scales = &app.chart_doc().composed.plots[0].scales;
        let sx = scales
            .get(brightfield_render::channel::Channel::X)
            .expect("x scale");
        let sy = scales
            .get(brightfield_render::channel::Channel::Y)
            .expect("y scale");
        #[allow(clippy::cast_possible_truncation)]
        egui::pos2(
            rect.min.x + sx.map_f64(2.412_345) as f32,
            rect.min.y + sy.map_f64(0.5) as f32,
        )
    };
    run(&mut app, vec![egui::Event::PointerMoved(bar)]);
    run(&mut app, Vec::new());
    run(&mut app, Vec::new());
    let tip = app
        .chart_doc()
        .hover_readout
        .as_ref()
        .and_then(|r| r.lines.iter().find(|l| l.starts_with("revenue:")).cloned())
        .expect("hovered a scaled revenue histogram bin");
    assert!(
        tip.contains('£') && tip.contains("bn"),
        "scaled histogram tooltip keeps currency symbol and bn unit after keeping preference: {tip}"
    );

    // Swap x from `revenue` to `share` via the shelf: the original `revenue (£bn)` title must be
    // cleared rather than left behind on the `share` axis.
    for (key, letter) in [(egui::Key::E, "e"), (egui::Key::X, "x")] {
        run(
            &mut app,
            vec![key_event(key), egui::Event::Text(letter.to_string())],
        );
        run(&mut app, Vec::new());
    }
    for (key, letter) in [(egui::Key::J, "j"), (egui::Key::K, "k")] {
        for _ in 0..5 {
            if app
                .protocol_model()
                .column_list()
                .and_then(|l| l.cursor().map(str::to_owned))
                .as_deref()
                == Some("share")
            {
                break;
            }
            run(
                &mut app,
                vec![key_event(key), egui::Event::Text(letter.to_string())],
            );
            run(&mut app, Vec::new());
        }
    }
    run(&mut app, vec![key_event(egui::Key::Enter)]);
    for _ in 0..3 {
        run(&mut app, Vec::new());
    }
    let swapped_xlabel = app
        .chart_doc()
        .live_spec()
        .and_then(|s| plot_at_path(s, &app.chart_doc().composed.plots[0].path))
        .and_then(|p| p.attributes.get("xLabel"))
        .cloned();
    assert_ne!(
        swapped_xlabel,
        Some(brightfield_spec::ast::SpecValue::String(
            "revenue (£bn)".to_string()
        )),
        "swapping x to another column clears the old generated revenue (£bn) title"
    );
}

#[test]
fn accepting_the_offer_while_another_protocol_opens_on_a_worker_is_refused_and_keeps_the_open() {
    let mut win = OpWindow::on_own_protocol(SAMPLE);
    let other = tempfile::Builder::new()
        .prefix("bf-axis-prefer-other-")
        .tempdir()
        .expect("temp dir");
    let csv = other.path().join("site_readings_sample.csv");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/site_readings_sample.csv"),
        &csv,
    )
    .expect("fixture copies");
    let opened = data_file::open(&csv.to_string_lossy()).expect("second fixture opens");
    opened
        .protocol
        .save_to(other.path())
        .expect("second Protocol saves");
    brightfield_shell::trust::Store::current()
        .trust(other.path())
        .expect("second Protocol trusted");

    // Start the second Protocol's worker open while the window has no unsaved edits,
    // so it runs on the worker and pauses before landing.
    let copy = grid_copy(&win);
    win.app.set_opening_protocols_on_a_worker(true);
    win.app.hold_worker_opens(true);
    win.app
        .open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            other.path().join("arcform.yaml"),
        ));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !win.app.worker_open_read() {
        assert!(
            std::time::Instant::now() < deadline,
            "second Protocol read on worker"
        );
        win.run(Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(win.app.opening_protocol().is_some());

    // While that worker open is paused, set xTickFormat on the current chart and click the offer.
    open_axis_format_row(&mut win, ShelfChannel::X, Some(INCOME));
    win.run(vec![
        key_event(egui::Key::L),
        egui::Event::Text("l".to_string()),
    ]);
    win.settle();
    assert!(current_format_row(&win)
        .format
        .and_then(|f| f.prefer_offer)
        .is_some());

    let toasts_before = win.app.toasts().len();
    let offer_rect = win
        .app
        .shelf_card_drawn()
        .expect("shelf card drawn")
        .list
        .settings
        .iter()
        .find(|r| r.name == FORMAT_ROW)
        .and_then(|r| r.prefer_rect)
        .expect("format preference offer is drawn");
    let at = offer_rect.center();
    win.run(vec![
        egui::Event::PointerMoved(at),
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    // One follow-up frame applies the card's reported click and paints the toast
    // before virtual time expires it.
    win.run(Vec::new());

    assert!(
        win.app.opening_protocol().is_some(),
        "in-flight worker open stays alive"
    );
    assert!(
        win.app.toasts().len() > toasts_before,
        "a warning toast says why the preference was not saved"
    );
    assert!(
        win.texts
            .iter()
            .any(|t| t.contains("once the window has finished what it is doing")),
        "settled-window notice drawn: {:?}",
        win.texts
    );
    assert_eq!(
        data_file::preference_of(&copy, INCOME).number_format,
        None,
        "nothing written to the record"
    );

    win.app.hold_worker_opens(false);
    while win.app.landed_open().is_none() && win.app.opening_protocol().is_some() {
        assert!(std::time::Instant::now() < deadline, "worker open lands");
        win.run(Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn kept_preference_survives_in_place_protocol_run_reload() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    open_axis_format_row(&mut win, ShelfChannel::X, Some(INCOME));
    // Step to `short` (~s) and keep as median_income's preference.
    for _ in 0..2 {
        win.run(vec![
            key_event(egui::Key::L),
            egui::Event::Text("l".to_string()),
        ]);
        win.settle();
    }
    click_prefer_offer(&mut win);
    assert_eq!(
        win.app
            .chart_doc()
            .column_facts()
            .get(INCOME)
            .and_then(|f| f.representation.cell_format.as_deref()),
        Some("~s")
    );

    // Completing a Protocol run calls `land_run`, which reloads ProtocolModel from `source`.
    // The kept preference must survive that in-place reload.
    win.run_to_end();
    assert_eq!(
        win.app
            .chart_doc()
            .column_facts()
            .get(INCOME)
            .and_then(|f| f.representation.cell_format.as_deref()),
        Some("~s"),
        "in-place Protocol run reload must keep the recorded preference representation"
    );
}

#[test]
fn second_layer_reading_another_table_offers_nothing_when_its_profiles_are_unavailable() {
    let mut win = OpWindow::on_copy_prepared(SAMPLE, |dir| {
        let data_file = dir.join(SAMPLE);
        let opened = data_file::open(&data_file.to_string_lossy()).expect("sample opens");
        opened.protocol.save_to(dir).expect("Protocol saves");

        let other_csv = dir.join("other_table.csv");
        std::fs::write(&other_csv, "median_income,other_metric\n1.5,10\n2.5,20\n")
            .expect("write other_table.csv");
        let chart_dir = dir.join("charts");
        std::fs::create_dir_all(&chart_dir).expect("charts dir");
        let yaml = format!(
            "data:\n  other_table:\n    file: {}\nplot:\n  - mark: dot\n    data: {{ from: california_housing_sample }}\n    x: median_income\n    y: population\n  - mark: dot\n    data: {{ from: other_table }}\n    x: median_income\n    y: other_metric\nxTickFormat: ',.2f'\nwidth: 600\nheight: 400\n",
            other_csv.display()
        );
        std::fs::write(chart_dir.join("two_layers.yaml"), yaml).expect("write two-layer chart");
    });

    // Open `two_layers` from the Protocol's chart chooser while layer 0 is active so `other_table`
    // has not been profiled into `layer_profiles` yet.
    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    let choices = win.app.which_chart_choices().expect("which-chart choices");
    let row = choices
        .iter()
        .position(|c| c.starts_with("two_layers "))
        .unwrap_or_else(|| panic!("no two_layers choice in {choices:?}"));
    for _ in 0..row {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.focus_pane(PaneKey::new(CHART)));
    win.settle();
    assert_eq!(
        win.app.shelf_layers().len(),
        2,
        "chart loaded both layers: {:?}",
        win.app.shelf_layers()
    );

    // Layer 0 reads the held table and offers to keep `,.2f` for `median_income`.
    open_axis_format_row(&mut win, ShelfChannel::X, None);
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        Some(FormatPreferenceOffer {
            column: INCOME.to_string(),
            kind: FormatKind::Number,
            specifier: ",.2f".to_string(),
        }),
        "layer 0 reading the held table offers the preference"
    );
    win.run(vec![key_event(egui::Key::Escape)]);
    win.run(Vec::new());
    win.run(vec![key_event(egui::Key::Escape)]);
    win.run(Vec::new());

    // Remove `other_table.csv` before layer 1 is profiled so `Session::profile_source("other_table")`
    // returns `ProfileOutcome::Failed` and `active_layer_profiles()` hits its `(held, true)` fallback.
    std::fs::remove_file(win.dir().join("other_table.csv")).expect("remove other_table.csv");
    win.app.select_shelf_layer(1);
    win.settle();
    assert_eq!(win.app.shelf_active_layer(), 1);

    // Open layer 1's x list: the columns listed prove `active_layer_profiles()` fell back to the
    // held table's columns (e.g. `population`, which `other_table` does not have).
    win.run(vec![
        key_event(egui::Key::E),
        egui::Event::Text("e".to_string()),
    ]);
    win.run(Vec::new());
    win.run(vec![
        key_event(egui::Key::X),
        egui::Event::Text("x".to_string()),
    ]);
    win.run(Vec::new());
    let listed: Vec<String> = win
        .app
        .protocol_model()
        .column_list()
        .expect("x column list open")
        .display()
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert!(
        listed.iter().any(|c| c == "population"),
        "expected active_layer_profiles() to fall back to the held table's columns, got: {listed:?}"
    );

    // Switch to settings -> format row: the chart already sets `xTickFormat: ',.2f'`, so if
    // the fallback boolean from `active_layer_profiles()` were trusted, `prefer_offer` would
    // offer to write `,.2f` to the held table's `median_income`.
    win.run(vec![key_event(egui::Key::Tab)]);
    win.settle();
    while win
        .app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor().map(|r| r.name))
        != Some(FORMAT_ROW)
    {
        win.run(vec![
            key_event(egui::Key::J),
            egui::Event::Text("j".to_string()),
        ]);
        win.run(Vec::new());
    }
    let row = current_format_row(&win);
    assert_eq!(row.value, "custom", "xTickFormat is set to ,.2f");
    assert_eq!(
        row.format.as_ref().and_then(|f| f.specifier.as_deref()),
        Some(",.2f")
    );
    assert_eq!(
        row.format.and_then(|f| f.prefer_offer),
        None,
        "a layer reading another table must not offer to write the held table's column preference even when active_layer_profiles() falls back"
    );
}

#[test]
fn second_layer_declaring_opened_for_another_file_offers_nothing() {
    let mut win = OpWindow::on_copy_prepared(SAMPLE, |dir| {
        let data_file = dir.join(SAMPLE);
        let opened = data_file::open(&data_file.to_string_lossy()).expect("sample opens");
        opened.protocol.save_to(dir).expect("Protocol saves");

        let other_csv = dir.join("other_opened.csv");
        std::fs::write(&other_csv, "median_income,other_metric\n1.5,10\n2.5,20\n")
            .expect("write other_opened.csv");
        let chart_dir = dir.join("charts");
        std::fs::create_dir_all(&chart_dir).expect("charts dir");
        // Layer 0 reads the Protocol's held table; layer 1 explicitly declares `data.opened.file`
        // pointing to a DIFFERENT file carrying a column also named `median_income`.
        let yaml = format!(
            "data:\n  opened:\n    file: {}\nplot:\n  - mark: dot\n    data: {{ from: california_housing_sample }}\n    x: median_income\n    y: population\n  - mark: dot\n    data: {{ from: opened }}\n    x: median_income\n    y: other_metric\nxTickFormat: ',.2f'\nwidth: 600\nheight: 400\n",
            other_csv.display()
        );
        std::fs::write(chart_dir.join("aliased_opened.yaml"), yaml)
            .expect("write aliased_opened chart");
    });

    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    let choices = win.app.which_chart_choices().expect("which-chart choices");
    let row = choices
        .iter()
        .position(|c| c.starts_with("aliased_opened "))
        .unwrap_or_else(|| panic!("no aliased_opened choice in {choices:?}"));
    for _ in 0..row {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.focus_pane(PaneKey::new(CHART)));
    win.settle();
    assert_eq!(win.app.shelf_layers().len(), 2);

    // Layer 0 (held table) offers the preference.
    open_axis_format_row(&mut win, ShelfChannel::X, None);
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        Some(FormatPreferenceOffer {
            column: INCOME.to_string(),
            kind: FormatKind::Number,
            specifier: ",.2f".to_string(),
        })
    );
    win.run(vec![key_event(egui::Key::Escape)]);
    win.run(Vec::new());
    win.run(vec![key_event(egui::Key::Escape)]);
    win.run(Vec::new());

    // Layer 1 (`from: opened`, explicitly backed by `other_opened.csv`) must NOT offer to write
    // into the held table's record.
    win.app.select_shelf_layer(1);
    win.settle();
    open_axis_format_row(&mut win, ShelfChannel::X, None);
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        None,
        "a layer whose data.opened.file points to another file must not offer a preference for the held table"
    );
}

#[test]
fn new_chart_histogram_offers_and_keeps_column_preference() {
    // Use a 2-column numeric CSV so New chart's suggestions include a plain `{ bin: col }` histogram.
    let mut win = OpWindow::on_inline_csv_prepared(
        "metrics.csv",
        "revenue,margin\n100,0.2\n250,0.4\n400,0.6\n550,0.8\n",
        |_| {},
    );
    win.app.open_queue().ask_verb("new-chart");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while win.app.four_square_cell_rect(0).is_none() || win.app.four_square_pending() {
        assert!(
            std::time::Instant::now() < deadline,
            "four-square did not finish composing"
        );
        win.run(Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let specs = win.app.four_square_specs().expect("four-square specs");
    let hist_cell = specs
        .iter()
        .position(|s| s.as_deref().is_some_and(|y| y.contains("bin:")))
        .unwrap_or_else(|| panic!("expected a binned histogram in four-square specs: {specs:?}"));
    let rect = win
        .app
        .four_square_cell_rect(hist_cell)
        .expect("histogram cell rect");
    win.click(rect.center());
    win.settle();
    assert!(
        win.app.chart_doc().tile_columns().is_empty(),
        "New chart draft clears tile_columns"
    );

    open_axis_format_row(&mut win, ShelfChannel::X, None);
    win.run(vec![
        key_event(egui::Key::L),
        egui::Event::Text("l".to_string()),
    ]);
    win.settle();
    let offer = current_format_row(&win)
        .format
        .and_then(|f| f.prefer_offer)
        .expect("binned histogram from New chart offers a column preference for its x column");
    assert!(
        offer.column == "revenue" || offer.column == "margin",
        "unexpected column: {offer:?}"
    );
    click_prefer_offer(&mut win);
    assert_eq!(
        current_format_row(&win).value,
        AUTO,
        "format row becomes auto after accepting the preference on a New chart histogram"
    );
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        None
    );
    assert_eq!(
        data_file::preference_of(&win.dir().join("metrics.csv"), &offer.column)
            .number_format
            .as_deref(),
        Some(offer.specifier.as_str())
    );
}

#[test]
fn hand_editing_datapackage_updates_cached_preferences_for_inspector_and_shelf() {
    let mut win = OpWindow::on_own_protocol(SAMPLE);
    // Prime the preference cache on one column (`population`).
    win.app.chart_doc_mut().select_column("population");
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.settle();
    assert!(
        win.app
            .inspector_format()
            .get()
            .expect("population drop-down")
            .choices[0]
            .current
    );

    // Edit datapackage.json directly on disk to record `~s` for `median_income`.
    let copy = grid_copy(&win);
    data_file::set_preference(
        &copy,
        INCOME,
        column_record::Prefer {
            number_format: Some("~s".to_string()),
            date_format: None,
        },
    )
    .expect("write external preference");

    // Selecting `median_income` in the inspector must pick up the hand-edited file immediately.
    win.app.chart_doc_mut().select_column(INCOME);
    win.settle();
    let checked = win
        .app
        .inspector_format()
        .get()
        .expect("median_income drop-down")
        .choices
        .into_iter()
        .find(|c| c.current)
        .expect("one row checked");
    assert_eq!(
        checked.format.as_deref(),
        Some("~s"),
        "inspector reads fresh preference after datapackage.json changes on disk"
    );

    // Opening the shelf and stepping `median_income` to `~s` must NOT offer to save `~s` again
    // because the cache saw the updated datapackage.json.
    open_axis_format_row(&mut win, ShelfChannel::X, Some(INCOME));
    for _ in 0..2 {
        win.run(vec![
            key_event(egui::Key::L),
            egui::Event::Text("l".to_string()),
        ]);
        win.settle();
    }
    assert_eq!(current_format_row(&win).value, "short");
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        None,
        "shelf does not re-offer a preference already recorded on disk"
    );
}

#[test]
fn clipped_offer_padding_only_is_not_clickable_and_records_no_offscreen_rect() {
    let ctx = egui::Context::default();
    let mut list = list_with_offer("revenue", "xTickFormat: ',.2f'");
    let draw_clipped = |list: &mut ColumnList, max_y: f32, events: Vec<egui::Event>| -> ListDrawn {
        let drawn: Rc<RefCell<Option<ListDrawn>>> = Rc::new(RefCell::new(None));
        let drawn_ref = Rc::clone(&drawn);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(240.0, 420.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| {
            design::apply(ui.ctx(), Mode::Light);
            let clip = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(240.0, max_y));
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(240.0, 420.0),
                )),
                |ui| {
                    ui.set_clip_rect(clip);
                    *drawn_ref.borrow_mut() = Some(list.show(ui, Mode::Light));
                },
            );
        });
        let out = drawn.borrow_mut().take().expect("list drew");
        out
    };
    // Warm up one frame so `design::apply` fonts settle before measuring row geometry.
    let _ = draw_clipped(&mut list, 420.0, Vec::new());
    let full = draw_clipped(&mut list, 420.0, Vec::new());
    let row = full
        .settings
        .iter()
        .find(|r| r.name == FORMAT_ROW)
        .expect("format row drawn");
    let full_offer = row.prefer_rect.expect("unclipped offer rect");
    let padding_y = full_offer.top() - 1.0;
    let half_text_y = full_offer.center().y;

    // Clip above the text so only the padding between the value line and the offer text is inside
    // clip_rect: prefer_rect must be None and clicking in that padding must not emit PreferFormat.
    let click_at = |pos: egui::Pos2| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    let padding_frame = draw_clipped(
        &mut list,
        full_offer.top() - 0.5,
        click_at(egui::pos2(full_offer.center().x, padding_y)),
    );
    let padding_row = padding_frame
        .settings
        .iter()
        .find(|r| r.name == FORMAT_ROW)
        .expect("format row drawn");
    assert_eq!(
        padding_row.prefer_rect, None,
        "padding-only clip must not record an off-screen prefer_rect"
    );
    assert!(
        !padding_frame
            .reports
            .iter()
            .any(|r| matches!(r, ListReport::PreferFormat(_))),
        "clicking padding when the offer text is clipped off-screen must not emit PreferFormat"
    );

    // Clip halfway through the offer text: prefer_rect must be clamped inside the clip rect.
    let partial_frame = draw_clipped(&mut list, half_text_y, Vec::new());
    let partial_row = partial_frame
        .settings
        .iter()
        .find(|r| r.name == FORMAT_ROW)
        .expect("format row drawn");
    let partial_rect = partial_row
        .prefer_rect
        .expect("partially visible offer records its visible rect");
    assert!(
        partial_rect.bottom() <= half_text_y + 0.01,
        "recorded prefer_rect must stay inside clip_rect: {partial_rect:?} vs max_y={half_text_y}"
    );
}

#[test]
fn derived_layer_keeps_offer_when_second_layer_declares_opened_for_another_file() {
    let mut win = OpWindow::on_copy_prepared(SAMPLE, |dir| {
        let data_file = dir.join(SAMPLE);
        let opened = data_file::open(&data_file.to_string_lossy()).expect("sample opens");
        opened.protocol.save_to(dir).expect("Protocol saves");

        let other_csv = dir.join("other_opened.csv");
        std::fs::write(&other_csv, "median_income,other_metric\n1.5,10\n2.5,20\n")
            .expect("write other_opened.csv");
        let chart_dir = dir.join("charts");
        std::fs::create_dir_all(&chart_dir).expect("charts dir");
        let yaml = format!(
            "data:\n  california_housing_sample_derived: 'SELECT median_income, population FROM california_housing_sample'\n  opened:\n    file: {}\nplot:\n  - mark: dot\n    data: {{ from: california_housing_sample_derived }}\n    x: median_income\n    y: population\n  - mark: dot\n    data: {{ from: opened }}\n    x: median_income\n    y: other_metric\nxTickFormat: ',.2f'\nwidth: 600\nheight: 400\n",
            other_csv.display()
        );
        std::fs::write(chart_dir.join("derived_and_opened.yaml"), yaml).expect("write chart");
    });

    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    let choices = win.app.which_chart_choices().expect("which-chart choices");
    let row = choices
        .iter()
        .position(|c| c.starts_with("derived_and_opened "))
        .unwrap_or_else(|| panic!("no derived_and_opened choice in {choices:?}"));
    for _ in 0..row {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.focus_pane(PaneKey::new(CHART)));
    win.settle();
    assert_eq!(win.app.shelf_layers().len(), 2);

    // Layer 0 reads `california_housing_sample_derived`, which derives from the held table and
    // must still offer to keep `,.2f` even though layer 1 declares `data.opened.file` for another
    // file.
    open_axis_format_row(&mut win, ShelfChannel::X, None);
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        Some(FormatPreferenceOffer {
            column: INCOME.to_string(),
            kind: FormatKind::Number,
            specifier: ",.2f".to_string(),
        }),
        "derived layer over held table keeps offer when another layer declares data.opened.file"
    );
    win.run(vec![key_event(egui::Key::Escape)]);
    win.run(Vec::new());
    win.run(vec![key_event(egui::Key::Escape)]);
    win.run(Vec::new());

    // Switch to layer 1 (`opened` backed by `other_opened.csv`): must offer nothing.
    win.app.select_shelf_layer(1);
    win.settle();
    open_axis_format_row(&mut win, ShelfChannel::X, None);
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        None,
        "layer 1 declaring data.opened.file for another file must not offer a preference"
    );
}

#[test]
fn derived_source_querying_another_table_offers_nothing() {
    let mut win = OpWindow::on_copy_prepared(SAMPLE, |dir| {
        let data_file = dir.join(SAMPLE);
        let opened = data_file::open(&data_file.to_string_lossy()).expect("sample opens");
        opened.protocol.save_to(dir).expect("Protocol saves");

        let other_csv = dir.join("other_opened.csv");
        std::fs::write(&other_csv, "median_income,other_metric\n1.5,10\n2.5,20\n")
            .expect("write other_opened.csv");
        let chart_dir = dir.join("charts");
        std::fs::create_dir_all(&chart_dir).expect("charts dir");
        // Layer 0 reads the Protocol's held table; layer 1 names `california_housing_sample_derived`,
        // but its SQL reads `opened` (pointed at another file) rather than
        // `california_housing_sample`.
        let yaml = format!(
            "data:\n  opened:\n    file: {}\n  california_housing_sample_derived: 'SELECT median_income, other_metric FROM opened'\nplot:\n  - mark: dot\n    data: {{ from: california_housing_sample }}\n    x: median_income\n    y: population\n  - mark: dot\n    data: {{ from: california_housing_sample_derived }}\n    x: median_income\n    y: other_metric\nxTickFormat: ',.2f'\nwidth: 600\nheight: 400\n",
            other_csv.display()
        );
        std::fs::write(chart_dir.join("spoofed_derived.yaml"), yaml).expect("write chart");
    });

    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    let choices = win.app.which_chart_choices().expect("which-chart choices");
    let row = choices
        .iter()
        .position(|c| c.starts_with("spoofed_derived "))
        .unwrap_or_else(|| panic!("no spoofed_derived choice in {choices:?}"));
    for _ in 0..row {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.focus_pane(PaneKey::new(CHART)));
    win.settle();
    assert_eq!(win.app.shelf_layers().len(), 2);

    // Layer 1 (`california_housing_sample_derived` reading `opened` instead of the held table)
    // yields `None` for `prefer_offer`.
    win.app.select_shelf_layer(1);
    win.settle();
    open_axis_format_row(&mut win, ShelfChannel::X, None);
    assert_eq!(
        current_format_row(&win).format.and_then(|f| f.prefer_offer),
        None,
        "a <table>_derived query reading another source must not offer a preference for the held table"
    );
}

#[test]
fn scaled_histogram_preserves_generated_scale_across_draft_preference_and_unstash() {
    let dir = tempfile::Builder::new()
        .prefix("bf-axis-prefer-draft-unstash-")
        .tempdir()
        .expect("temp dir");
    let path = dir.path().join("gbp.csv");
    std::fs::write(
        &path,
        "revenue,share\n\"£2,412,345,000.00\",45%\n\"£500,000,000.00\",10%\n\"£3,100,000,000.00\",80%\n",
    )
    .expect("write csv");
    let mut record = column_record::SourceRecord::default();
    record.fields.insert(
        "revenue".to_string(),
        column_record::FieldRecord {
            label: Some("finance.currency.amount".to_string()),
            nominated: true,
            ..column_record::FieldRecord::default()
        },
    );
    let package = column_record::flat_record_path(&path).expect("record path");
    column_record::write_record(&package, data_file::SOURCE, &record).expect("write record");

    let boot = Boot::data_file_with(
        &path.to_string_lossy(),
        &OpenOptions {
            type_source: None,
            ..OpenOptions::default()
        },
    )
    .expect("file opens");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    app.set_history(Some(brightfield_protocol::HistoryStore::At(
        dir.path().join("history"),
    )));
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let time = std::cell::Cell::new(0.0_f64);
    let mut run = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let now = time.get() + 0.5;
        time.set(now);
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(now),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };
    let click = |run: &mut dyn FnMut(&mut MeridianApp, Vec<egui::Event>),
                 app: &mut MeridianApp,
                 at: egui::Pos2| {
        run(
            app,
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        for _ in 0..3 {
            run(app, Vec::new());
        }
    };
    for _ in 0..3 {
        run(&mut app, Vec::new());
    }
    if app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        app.open_queue().ask_verb("show-chart");
        for _ in 0..3 {
            run(&mut app, Vec::new());
        }
    }

    // Open New chart draft (stashing the still-unmodified scaled revenue histogram).
    app.open_queue().ask_verb("new-chart");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.four_square_cell_rect(0).is_none() || app.four_square_pending() {
        assert!(
            std::time::Instant::now() < deadline,
            "four-square did not finish composing"
        );
        run(&mut app, Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let cell = app.four_square_cell_rect(0).expect("four-square cell");
    click(&mut run, &mut app, cell.center());

    // Set x to `revenue`, step format to `$,f`, and keep the preference while inside the draft.
    assert!(app.focus_pane(PaneKey::new(CHART)));
    for _ in 0..2 {
        run(&mut app, Vec::new());
    }
    for (key, letter) in [(egui::Key::E, "e"), (egui::Key::X, "x")] {
        run(
            &mut app,
            vec![key_event(key), egui::Event::Text(letter.to_string())],
        );
        run(&mut app, Vec::new());
    }
    if app
        .protocol_model()
        .column_list()
        .and_then(|l| l.cursor().map(str::to_owned))
        .as_deref()
        != Some("revenue")
    {
        for (key, letter) in [(egui::Key::J, "j"), (egui::Key::K, "k")] {
            for _ in 0..4 {
                if app
                    .protocol_model()
                    .column_list()
                    .and_then(|l| l.cursor().map(str::to_owned))
                    .as_deref()
                    == Some("revenue")
                {
                    break;
                }
                run(
                    &mut app,
                    vec![key_event(key), egui::Event::Text(letter.to_string())],
                );
                run(&mut app, Vec::new());
            }
        }
        run(&mut app, vec![key_event(egui::Key::Enter)]);
        for _ in 0..3 {
            run(&mut app, Vec::new());
        }
        for (key, letter) in [(egui::Key::E, "e"), (egui::Key::X, "x")] {
            run(
                &mut app,
                vec![key_event(key), egui::Event::Text(letter.to_string())],
            );
            run(&mut app, Vec::new());
        }
    }
    run(&mut app, vec![key_event(egui::Key::Tab)]);
    run(&mut app, Vec::new());
    while app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor().map(|r| r.name))
        != Some(FORMAT_ROW)
    {
        run(
            &mut app,
            vec![key_event(egui::Key::J), egui::Event::Text("j".to_string())],
        );
        run(&mut app, Vec::new());
    }
    for _ in 0..8 {
        if app
            .protocol_model()
            .column_list()
            .and_then(|l| l.setting_cursor())
            .and_then(|r| r.format.as_ref())
            .and_then(|f| f.prefer_offer.as_ref())
            .is_some_and(|o| o.specifier == "$,f")
        {
            break;
        }
        run(
            &mut app,
            vec![key_event(egui::Key::L), egui::Event::Text("l".to_string())],
        );
        run(&mut app, Vec::new());
    }
    let offer_rect = app
        .shelf_card_drawn()
        .expect("card drawn")
        .list
        .settings
        .iter()
        .find(|r| r.name == FORMAT_ROW)
        .and_then(|r| r.prefer_rect)
        .expect("offer drawn in draft");
    click(&mut run, &mut app, offer_rect.center());
    assert_eq!(
        data_file::preference_of(&path, "revenue")
            .number_format
            .as_deref(),
        Some("$,f")
    );

    // Close the shelf card, then dismiss the draft via Cmd+W back to the stashed scaled revenue
    // histogram (`unstash` + `set_column_facts`).
    run(&mut app, vec![key_event(egui::Key::Escape)]);
    run(&mut app, Vec::new());
    run(&mut app, vec![key_event(egui::Key::Escape)]);
    run(&mut app, Vec::new());
    let cmd = egui::Modifiers {
        command: true,
        mac_cmd: true,
        ..egui::Modifiers::NONE
    };
    let cmd_w = egui::Event::Key {
        key: egui::Key::W,
        physical_key: Some(egui::Key::W),
        pressed: true,
        repeat: false,
        modifiers: cmd,
    };
    let now = time.get() + 0.5;
    time.set(now);
    let raw = egui::RawInput {
        screen_rect: Some(screen),
        time: Some(now),
        modifiers: cmd,
        events: vec![cmd_w],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    for _ in 0..4 {
        run(&mut app, Vec::new());
    }
    assert!(
        app.draft().is_none(),
        "Cmd+W dismissed the draft back to the stashed scaled histogram"
    );

    // Also verify `set_column_facts` refresh keeps the preserved scale and title unit intact.
    let refreshed_cols: Vec<_> = app.protocol_model().columns().to_vec();
    app.chart_doc_mut().set_column_facts(&refreshed_cols);
    run(&mut app, Vec::new());

    // Hovering the 2.412 bn bar on the unstashed scaled histogram still prints £ and bn.
    let bar = {
        let rect = app.composed_plot_rects()[0];
        let scales = &app.chart_doc().composed.plots[0].scales;
        let sx = scales
            .get(brightfield_render::channel::Channel::X)
            .expect("x scale");
        let sy = scales
            .get(brightfield_render::channel::Channel::Y)
            .expect("y scale");
        #[allow(clippy::cast_possible_truncation)]
        egui::pos2(
            rect.min.x + sx.map_f64(2.412_345) as f32,
            rect.min.y + sy.map_f64(0.5) as f32,
        )
    };
    run(&mut app, vec![egui::Event::PointerMoved(bar)]);
    run(&mut app, Vec::new());
    run(&mut app, Vec::new());
    let tip = app
        .chart_doc()
        .hover_readout
        .as_ref()
        .and_then(|r| r.lines.iter().find(|l| l.starts_with("revenue:")).cloned())
        .expect("hovered unstashed scaled revenue histogram bin");
    assert!(
        tip.contains('£') && tip.contains("bn"),
        "unstashed scaled histogram keeps £ and bn in bin tooltip after draft preference: {tip}"
    );
}

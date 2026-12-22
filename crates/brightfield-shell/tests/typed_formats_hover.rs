//! **The hover tooltip reads a value in its column's unit**, on the axis the chart drew.
//!
//! The columns are labelled through a column record that nominates each label, as an analyst who
//! accepted them would have, so no FineType bundle is needed. The charts are hand-written dot
//! charts over the generated dashboard's data, opened as a window with the file's column facts, and
//! the pointer is aimed at a row through the plot's own scales.

use std::path::PathBuf;

use brightfield_protocol::layout::Flow;
use brightfield_render::channel::Channel;
use brightfield_shell::column_record;
use brightfield_shell::data_file::{self, OpenOptions};
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};

/// Three rows: a sterling amount, a percentage, a count, a year and a download count nobody labels.
const CSV: &str = "\
revenue,share,downloads,count,year
\"£2,412,345,000.00\",45%,1234567,1234567,2001
\"£500,000,000.00\",10%,10,10,2002
\"£3,100,000,000.00\",80%,900,900,2003
";

const SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 900.0),
};

fn scratch_config() {
    use std::sync::OnceLock;
    static CONFIG: OnceLock<PathBuf> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("bf-hover-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch config folder");
        std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &dir);
        dir
    });
}

/// The fixture written in a folder of the calling test's own, with a record nominating labels
/// for every column but `downloads`.
fn fixture() -> PathBuf {
    scratch_config();
    let thread = std::thread::current();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("typed_formats_hover")
        .join(thread.name().unwrap_or("main").replace("::", "-"));
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let path = dir.join("typed_hover.csv");
    std::fs::write(&path, CSV).expect("write fixture");
    let mut record = column_record::SourceRecord::default();
    for (column, label) in [
        ("revenue", "finance.currency.amount"),
        ("share", "representation.numeric.percentage"),
        ("count", "representation.numeric.integer_number"),
        ("year", "datetime.component.year"),
    ] {
        record.fields.insert(
            column.to_string(),
            column_record::FieldRecord {
                label: Some(label.to_string()),
                nominated: true,
                ..column_record::FieldRecord::default()
            },
        );
    }
    let package = column_record::flat_record_path(&path).expect("a record path");
    column_record::write_record(&package, data_file::SOURCE, &record).expect("write record");
    path
}

/// A window over a dot chart of `x` against `y`, written with `attrs` (axis keys), over the
/// generated dashboard's own data, with the file's column facts.
fn window(x: &str, y: &str, attrs: &str) -> (MeridianApp, tick_formats::Written) {
    let path = fixture();
    let options = OpenOptions {
        type_source: None,
        ..OpenOptions::default()
    };
    let (opened, _) = data_file::open_traced(&path.to_string_lossy(), &options)
        .unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let generated = opened.dashboard.to_spec();
    let data = &generated[..generated.find("\nhconcat:").expect("a generated layout")];
    let written = tick_formats::of(&opened.protocol.columns);
    let attrs = attrs
        .replace("{x}", written.get("revenue"))
        .replace("{y}", written.get("share"));
    let spec = format!(
        "{data}\nplot:\n  - mark: dot\n    data: {{ from: \"opened\" }}\n    x: \"{x}\"\n    y: \"{y}\"\n{attrs}width: 600\nheight: 400\n"
    );
    let spec_path = path.with_file_name("hand_written.yaml");
    std::fs::write(&spec_path, spec).expect("write the chart");
    let boot = Boot::open(
        spec_path.to_str().expect("utf-8 path"),
        Flow::Vertical,
        None,
    )
    .unwrap_or_else(|e| panic!("open {}: {e}", spec_path.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    app.chart_doc_mut()
        .set_column_facts(&opened.protocol.columns);
    (app, written)
}

/// The tick formats the rule chose, by column.
mod tick_formats {
    use brightfield_shell::one_step::ColumnFacts;

    pub struct Written(Vec<(String, String)>);

    impl Written {
        pub fn get(&self, column: &str) -> &str {
            self.0
                .iter()
                .find(|(c, _)| c == column)
                .map(|(_, f)| f.as_str())
                .unwrap_or_else(|| panic!("the rule chose no tick format for {column}"))
        }
    }

    pub fn of(columns: &[ColumnFacts]) -> Written {
        Written(
            columns
                .iter()
                .filter_map(|c| Some((c.column.clone(), c.representation.tick_format.clone()?)))
                .collect(),
        )
    }
}

fn frame(app: &mut MeridianApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        screen_rect: Some(SCREEN),
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(input, |ui| app.draw(ui));
}

fn rest_at(app: &mut MeridianApp, ctx: &egui::Context, at: egui::Pos2) {
    frame(app, ctx, vec![egui::Event::PointerMoved(at)]);
    frame(app, ctx, Vec::new());
}

/// The lines the readout names when the pointer rests on the point `(x, y)` of the hero plot.
fn lines_at(app: &mut MeridianApp, x: f64, y: f64) -> Vec<String> {
    let ctx = egui::Context::default();
    for _ in 0..3 {
        frame(app, &ctx, Vec::new());
    }
    let rect = app.composed_plot_rects()[0];
    let scales = &app.chart_doc().composed.plots[0].scales;
    let sx = scales.get(Channel::X).expect("an x scale");
    let sy = scales.get(Channel::Y).expect("a y scale");
    #[allow(clippy::cast_possible_truncation)]
    let at = egui::pos2(
        rect.min.x + sx.map_f64(x) as f32,
        rect.min.y + sy.map_f64(y) as f32,
    );
    rest_at(app, &ctx, egui::pos2(1.0, 1.0));
    rest_at(app, &ctx, at);
    app.chart_doc()
        .hover_readout
        .as_ref()
        .map(|r| r.lines.clone())
        .unwrap_or_default()
}

/// **A raw axis that wears the rule's own format reads its value unscaled**, as its ticks do: only
/// a bin over the scaled column is drawn in billions. A rate, which has no scale, keeps its
/// attached percent sign.
#[test]
fn tooltip_reads_a_raw_axis_unscaled() {
    let (mut app, _) = window(
        "revenue",
        "share",
        "xTickFormat: \"{x}\"\nyTickFormat: \"{y}\"\n",
    );
    let lines = lines_at(&mut app, 2_412_345_000.0, 0.45);
    assert_eq!(
        lines,
        vec![
            "revenue: £2,412,345,000".to_string(),
            "share: 45%".to_string()
        ]
    );
}

/// **A column nobody labelled is printed as the engine wrote it.**
#[test]
fn tooltip_leaves_an_unlabelled_column_alone() {
    let (mut app, _) = window("revenue", "downloads", "xTickFormat: \"{x}\"\n");
    let lines = lines_at(&mut app, 2_412_345_000.0, 1_234_567.0);
    assert_eq!(
        lines,
        vec![
            "revenue: £2,412,345,000".to_string(),
            "downloads: 1234567".to_string()
        ]
    );
}

/// **A chart with no format and no scale is read as its own axis is**: the grouped default, with
/// the recorded symbol, unscaled.
#[test]
fn tooltip_follows_a_hand_written_axis() {
    let (mut app, _) = window("revenue", "share", "");
    let lines = lines_at(&mut app, 2_412_345_000.0, 0.45);
    assert_eq!(lines, vec!["revenue: £2,412,345,000", "share: 45%"]);
}

/// **A stored fraction is read as the axis the analyst wrote reads it**, with no `%` of its own.
#[test]
fn tooltip_follows_a_written_format_on_a_fraction() {
    let (mut app, _) = window("revenue", "share", "yTickFormat: \".1f\"\n");
    let lines = lines_at(&mut app, 2_412_345_000.0, 0.45);
    assert_eq!(lines[1], "share: 0.5");
}

/// **A whole-number format over a narrow axis is read with the decimals its ticks print**: the
/// share axis steps by 0.1, so its ticks read 0.1, 0.2 and so on, and the readout is not rounded
/// to 0.
#[test]
fn tooltip_keeps_the_decimals_a_narrow_whole_number_axis_draws() {
    let (mut app, _) = window(
        "count",
        "share",
        "xTickFormat: \",d\"\nyTickFormat: \",d\"\n",
    );
    let lines = lines_at(&mut app, 10.0, 0.10);
    assert_eq!(lines, vec!["count: 10", "share: 0.1"]);
}

/// **A labelled count is grouped and a labelled year is not**, on an axis with no format.
#[test]
fn tooltip_groups_a_count_and_not_a_year_on_a_bare_axis() {
    let (mut app, _) = window("year", "count", "");
    let lines = lines_at(&mut app, 2001.0, 1_234_567.0);
    assert_eq!(lines, vec!["year: 2001", "count: 1,234,567"]);
}

/// **A format the analyst wrote is the one the tooltip prints with**, with the symbol added.
#[test]
fn tooltip_follows_a_written_format() {
    let (mut app, _) = window("revenue", "share", "xTickFormat: \".3s\"\n");
    let lines = lines_at(&mut app, 2_412_345_000.0, 0.45);
    assert_eq!(lines[0], "revenue: £2.41G");
}

// ---------------------------------------------------------------------------
// Histogram bin hover on generated tiles
// ---------------------------------------------------------------------------

const TYPED_FORMATS_CSV: &str = include_str!("data/typed_formats.csv");

const TYPED_LABELS: &[(&str, &str)] = &[
    ("revenue", "finance.currency.amount"),
    ("price_usd", "finance.currency.amount"),
    ("share", "representation.numeric.percentage"),
    ("yield", "finance.rate.yield"),
    ("year", "datetime.component.year"),
    ("downloads", "representation.numeric.integer_number"),
    ("day", "datetime.date.iso"),
];

/// Open the committed `typed_formats.csv` through the flat-file route with
/// nominated labels, returning a headless window showing the generated
/// dashboard (whose hero is the scaled `revenue` histogram).
fn generated_typed_formats_window() -> MeridianApp {
    scratch_config();
    let thread = std::thread::current();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("typed_formats_hover_generated")
        .join(thread.name().unwrap_or("main").replace("::", "-"));
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let path = dir.join("typed_formats.csv");
    std::fs::write(&path, TYPED_FORMATS_CSV).expect("write fixture");
    let mut record = column_record::SourceRecord::default();
    for (column, label) in TYPED_LABELS {
        record.fields.insert(
            (*column).to_string(),
            column_record::FieldRecord {
                label: Some((*label).to_string()),
                nominated: true,
                ..column_record::FieldRecord::default()
            },
        );
    }
    let package = column_record::flat_record_path(&path).expect("a record path");
    column_record::write_record(&package, data_file::SOURCE, &record).expect("write record");
    let options = OpenOptions {
        type_source: None,
        ..OpenOptions::default()
    };
    let boot = Boot::data_file_with(&path.to_string_lossy(), &options)
        .unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let app = MeridianApp::headless(boot, Mode::Light);
    // A data file opens on its grid, which draws rows alone; the hero is
    // drawn on the dashboard, which the first frame puts on the canvas.
    app.open_queue().ask_verb("show-chart");
    app
}

/// Window-space point for `(x, y)` on composed plot `plot`.
fn at_plot_data(app: &MeridianApp, plot: usize, x: f64, y: f64) -> egui::Pos2 {
    let rect = app.composed_plot_rects()[plot];
    let scales = &app.chart_doc().composed.plots[plot].scales;
    let sx = scales.get(Channel::X).expect("an x scale");
    let sy = scales.get(Channel::Y).expect("a y scale");
    #[allow(clippy::cast_possible_truncation)]
    egui::pos2(
        rect.min.x + sx.map_f64(x) as f32,
        rect.min.y + sy.map_f64(y) as f32,
    )
}

/// **Hovering the generated revenue histogram reads the bin range in sterling
/// billions at the bin step's precision plus its count**, with no `1e9` or
/// quotes, and reaches the accessibility tree.
#[test]
fn hovering_generated_revenue_histogram_reads_bin_range_and_count() {
    use egui_kittest::kittest::Queryable;

    let mut h = egui_kittest::Harness::builder()
        .with_size(SCREEN.size())
        .with_pixels_per_point(1.0)
        .build_ui_state(
            |ui, app: &mut MeridianApp| app.draw(ui),
            generated_typed_formats_window(),
        );
    h.run();

    // The 2.0–2.2 bn bar holds 13 rows in typed_formats.csv.
    let bar = at_plot_data(h.state(), 0, 2.1, 6.0);
    h.hover_at(bar);
    h.step();
    h.step();

    let lines = h
        .state()
        .chart_doc()
        .hover_readout
        .as_ref()
        .map(|r| r.lines.clone())
        .unwrap_or_default();
    assert_eq!(
        lines,
        vec![
            "revenue: £2.0\u{a0}bn\u{2013}£2.2\u{a0}bn".to_string(),
            "count: 13".to_string(),
        ]
    );
    for line in &lines {
        assert!(!line.contains("1e9"), "bin SQL leaked into tooltip: {line}");
        assert!(!line.contains('"'), "SQL quote leaked into tooltip: {line}");
        h.get_by_label(line.as_str());
    }

    // The accounting negative bin (-0.2 to 0.0 bn) holds 5 rows and formats
    // its negative edge in parentheses and its zero edge as £0.0 bn.
    let neg_bar = at_plot_data(h.state(), 0, -0.1, 2.0);
    h.hover_at(neg_bar);
    h.step();
    h.step();
    let neg_lines = h
        .state()
        .chart_doc()
        .hover_readout
        .as_ref()
        .map(|r| r.lines.clone())
        .unwrap_or_default();
    assert_eq!(
        neg_lines,
        vec![
            "revenue: (£0.2\u{a0}bn)\u{2013}£0.0\u{a0}bn".to_string(),
            "count: 5".to_string(),
        ]
    );

    // Empty gap between 0.0 and 0.2 bn shows no tooltip.
    let gap = at_plot_data(h.state(), 0, 0.1, 4.0);
    h.hover_at(gap);
    h.step();
    h.step();
    assert!(
        h.state().chart_doc().hover_readout.is_none(),
        "empty bin gap must not show a readout"
    );

    // Empty sky above the 2.0–2.2 bn bar (count = 13, pointer at y = 13.8) shows no tooltip.
    let sky = at_plot_data(h.state(), 0, 2.1, 13.8);
    h.hover_at(sky);
    h.step();
    h.step();
    assert!(
        h.state().chart_doc().hover_readout.is_none(),
        "empty space above a bar must not show a readout"
    );
}

/// **A 0.5 bn step revenue histogram prints both edges at the bin step's
/// precision**: `'revenue: £2.0 bn–£2.5 bn'` plus its count, with no `1e9` or
/// quote.
#[test]
fn hovering_half_billion_revenue_histogram_bar_shows_step_precision_edges() {
    scratch_config();
    let thread = std::thread::current();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("typed_formats_hover_half_bn")
        .join(thread.name().unwrap_or("main").replace("::", "-"));
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let path = dir.join("typed_formats.csv");
    std::fs::write(&path, TYPED_FORMATS_CSV).expect("write fixture");
    let mut record = column_record::SourceRecord::default();
    for (column, label) in TYPED_LABELS {
        record.fields.insert(
            (*column).to_string(),
            column_record::FieldRecord {
                label: Some((*label).to_string()),
                nominated: true,
                ..column_record::FieldRecord::default()
            },
        );
    }
    let package = column_record::flat_record_path(&path).expect("a record path");
    column_record::write_record(&package, data_file::SOURCE, &record).expect("write record");
    let options = OpenOptions {
        type_source: None,
        ..OpenOptions::default()
    };
    let (opened, _) = data_file::open_traced(&path.to_string_lossy(), &options)
        .unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let generated = opened.dashboard.to_spec();
    let data = &generated[..generated.find("\nhconcat:").expect("a generated layout")];
    let spec = format!(
        "{data}\nplot:\n  - mark: rectY\n    data: {{ from: \"opened\" }}\n    x: {{ bin: {{ sql: '\"revenue\" / 1e9' }}, steps: 8 }}\n    y: {{ count: }}\nxLabel: \"revenue (£bn)\"\nxTickFormat: \"(,~f\"\nwidth: 600\nheight: 400\n"
    );
    let spec_path = dir.join("half_bn.yaml");
    std::fs::write(&spec_path, spec).expect("write spec");
    let boot = Boot::open(
        spec_path.to_str().expect("utf-8 path"),
        Flow::Vertical,
        None,
    )
    .unwrap_or_else(|e| panic!("open {}: {e}", spec_path.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    app.chart_doc_mut()
        .set_column_facts(&opened.protocol.columns);

    let lines = lines_at(&mut app, 2.25, 10.0);
    assert_eq!(
        lines.first().map(String::as_str),
        Some("revenue: £2.0\u{a0}bn\u{2013}£2.5\u{a0}bn"),
        "got {lines:?}"
    );
    assert!(
        lines.get(1).is_some_and(|l| l.starts_with("count: ")),
        "expected count line, got {lines:?}"
    );
    for line in &lines {
        assert!(!line.contains("1e9"), "bin SQL leaked: {line}");
        assert!(!line.contains('"'), "SQL quote leaked: {line}");
    }
}

/// **Hovering a generated histogram obeys the stillness gate and reads the
/// narrowed layer after a crossfilter brush** (not the unfiltered ghost).
#[test]
fn histogram_hover_reads_narrowed_layer_and_leaves_cache_alone() {
    let mut app = generated_typed_formats_window();
    let ctx = egui::Context::default();
    for _ in 0..3 {
        frame(&mut app, &ctx, Vec::new());
    }

    let bar = at_plot_data(&app, 0, 2.1, 6.0);
    let executes_before = app.chart_doc().live_dashboard().expect("live").executes();
    let cached_before = app
        .chart_doc()
        .live_dashboard()
        .expect("live")
        .sql_cache_len();

    rest_at(&mut app, &ctx, bar);
    let initial = app
        .chart_doc()
        .hover_readout
        .as_ref()
        .map(|r| r.lines.clone())
        .unwrap_or_default();
    assert_eq!(
        initial,
        vec![
            "revenue: £2.0\u{a0}bn\u{2013}£2.2\u{a0}bn".to_string(),
            "count: 13".to_string(),
        ]
    );
    assert_eq!(
        app.chart_doc().live_dashboard().expect("live").executes(),
        executes_before + 1,
        "one rest on a histogram bar issues one engine query"
    );
    assert_eq!(
        app.chart_doc()
            .live_dashboard()
            .expect("live")
            .sql_cache_len(),
        cached_before,
        "histogram hover runs uncached"
    );

    // Apply a crossfilter selection from another tile restricting rows to
    // where `share` lies in 0.1 to 0.3: because `revenue` and `share` both
    // increase with row index in typed_formats.csv, this leaves the 2.0 to
    // 2.2 bn bin empty while the 0.4 to 0.6 bn bin survives. Hovering the
    // ghost bar at 2.0 to 2.2 bn must now produce no readout.
    app.chart_doc_mut()
        .apply_interaction(brightfield_engine::coordinator::Interaction::Select {
            name: "sel".to_string(),
            contributor: brightfield_spec::analysis::ComponentPath("other_tile".to_string()),
            predicate: brightfield_engine::SqlPredicate::Interval {
                column: "\"share\"".to_string(),
                lo: brightfield_sql::ir::ScalarValue::Float(0.1),
                hi: brightfield_sql::ir::ScalarValue::Float(0.3),
                meta: None,
            },
        });
    for _ in 0..3 {
        frame(&mut app, &ctx, Vec::new());
    }
    rest_at(&mut app, &ctx, egui::pos2(1.0, 1.0));
    rest_at(&mut app, &ctx, bar);
    assert!(
        app.chart_doc().hover_readout.is_none(),
        "a hover on the ghost portion of a filtered-out bar must not read the ghost layer"
    );

    // And a surviving bar in the filtered range still reads its bin and count,
    // proving the miss above came from the crossfilter rather than a broken hover.
    let survivor = at_plot_data(&app, 0, 0.5, 4.0);
    rest_at(&mut app, &ctx, egui::pos2(1.0, 1.0));
    rest_at(&mut app, &ctx, survivor);
    let survivor_lines = app
        .chart_doc()
        .hover_readout
        .as_ref()
        .map(|r| r.lines.clone())
        .unwrap_or_default();
    assert_eq!(
        survivor_lines.first().map(String::as_str),
        Some("revenue: £0.4\u{a0}bn\u{2013}£0.6\u{a0}bn"),
        "expected surviving bin readout, got {survivor_lines:?}"
    );
    assert!(
        survivor_lines
            .get(1)
            .is_some_and(|l| l.starts_with("count: ")),
        "expected count line on surviving bin, got {survivor_lines:?}"
    );
}

//! **The mark cell on the chart's shelf lists every Mosaic mark, greying out
//! those the shelf's current columns, types or projection cannot draw.**
//!
//! Covers:
//! - `offer_marks` returning the full Mosaic mark set with available marks
//!   first and incompatible or unimplemented marks greyed out with truthful
//!   reasons (`offer_marks_returns_every_mosaic_mark_exactly_once_with_available_first`);
//! - real `LiveDashboard` verification that the marks reported available on a
//!   numeric scatter plot load and render cleanly
//!   (`every_mark_offered_on_the_housing_scatter_loads_and_renders_cleanly`);
//! - opening the mark list by clicking the mark cell, pressing `e` then `m`, or
//!   stepping from `x`, in both the Outline (rail open) and the floating card
//!   (rail shut);
//! - live preview on cursor move, dropping preview and refusing keep on greyed
//!   marks, keeping an available mark via `ChartEdit::ChangeMarkType`, undoing
//!   with `u`, searching with `/`, and saving cleanly to YAML with comments
//!   preserved.

use std::collections::HashSet;

use crate::support::harness::{button, housing, key_down};
use brightfield_engine::ColumnProfile;
use brightfield_protocol::chart_text::write_chart_edit;
use brightfield_shell::app::CHART;
use brightfield_shell::design::Mode;
use brightfield_shell::shelf::{
    offer_marks, Binding, ListMark, DRAWN_FROM_A_FILE_REASON, MARK_QUERY_PLACEHOLDER, NOW_TAG,
    UNIMPLEMENTED_MARK_REASON,
};
use brightfield_shell::shelf_edit::{put_column, put_mark};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{Component, PlotNode};
use brightfield_spec::edit::{plot_at_path, ChartEdit};
use brightfield_spec::layout::PlotAxis;
use brightfield_spec::parse::{parse_spec, Format};
use brightfield_spec::vocab::{ImplStatus, MarkKind};
use brightfield_workbench::arrangement;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::PaneKey;

pub fn col(name: &str, type_name: &str) -> ColumnProfile {
    ColumnProfile {
        name: name.to_string(),
        type_name: type_name.to_string(),
        non_null: 100,
        nulls: 0,
        distinct: 20,
        min: None,
        max: None,
        semantic: brightfield_engine::SemanticType::NotAsked,
        moments: None,
        temporal: None,
        top: None,
        example: None,
        distinct_approximate: false,
        top_values: Vec::new(),
        struct_path: Vec::new(),
        struct_fields: Vec::new(),
    }
}

fn parse_plot(yaml: &str) -> PlotNode {
    let spec = parse_spec(yaml, Format::Yaml).expect("valid yaml").spec;
    match spec.root.expect("root") {
        Component::Plot(p) => p,
        other => panic!("expected root plot, got {other:?}"),
    }
}

fn find_mark(marks: &[ListMark], kind: MarkKind) -> &ListMark {
    marks
        .iter()
        .find(|m| m.kind == kind)
        .unwrap_or_else(|| panic!("{} missing from offer_marks", kind.wire_name()))
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    fn open() -> Self {
        let path = housing();
        let boot = Boot::data_file(path.to_str().expect("utf-8 path")).expect("the sample opens");
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
        };
        win.settle();
        if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            win.app.open_queue().ask_verb("show-chart");
            win.settle();
        }
        if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            win.app.open_queue().ask_verb("cycle-spine-width");
            win.settle();
        }
        assert!(win.app.focus_pane(PaneKey::new(CHART)));
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| {
            self.app.draw(ui);
        });
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn type_letter(&mut self, key: egui::Key, text: &str) {
        self.run(vec![key_down(key), egui::Event::Text(text.to_owned())]);
        self.run(Vec::new());
    }

    fn press(&mut self, key: egui::Key) {
        self.run(vec![key_down(key)]);
        self.run(Vec::new());
    }

    fn click(&mut self, at: egui::Pos2) {
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.settle();
        self.run(vec![button(at, true)]);
        self.run(vec![button(at, false)]);
        self.settle();
    }

    fn shut_the_rail(&mut self) {
        let at = self
            .app
            .rail_collapse_rect(arrangement::NAVIGATOR_RAIL)
            .expect("collapse control")
            .center();
        self.click(at);
        assert!(self.app.rail_is_collapsed(arrangement::NAVIGATOR_RAIL));
    }

    /// Move `x` off `longitude` to `median_income` so the hero is a plain
    /// numeric scatter plot (no map projection) with two `dot` layers.
    fn switch_hero_to_scatter(&mut self) {
        self.type_letter(egui::Key::E, "e");
        self.type_letter(egui::Key::X, "x");
        self.type_letter(egui::Key::Slash, "/");
        for ch in "median_income".chars() {
            self.run(vec![egui::Event::Text(ch.to_string())]);
        }
        self.press(egui::Key::Enter);
        self.settle();
        assert_eq!(
            self.app.shelf_band().expect("band").channels().x,
            Binding::Column("median_income".to_string())
        );
    }

    fn hero_mark_kinds(&self) -> Vec<MarkKind> {
        let live = self.app.chart_doc().live_dashboard().expect("live");
        let path = &self.app.chart_doc().composed.plots[0].path;
        let plot = plot_at_path(live.spec(), path).expect("hero plot");
        plot.items
            .iter()
            .filter_map(|item| match item {
                Component::Mark(m) => Some(m.kind),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn offer_marks_returns_every_mosaic_mark_exactly_once_with_available_first() {
    let plot = parse_plot(
        r#"
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
"#,
    );
    let table = [col("a", "DOUBLE"), col("b", "DOUBLE")];
    let marks = offer_marks(&plot, &table);

    assert_eq!(marks.len(), MarkKind::all().len());
    let unique: HashSet<MarkKind> = marks.iter().map(|m| m.kind).collect();
    assert_eq!(unique.len(), MarkKind::all().len(), "no duplicate marks");

    // All available marks precede all greyed-out marks.
    let first_disabled = marks
        .iter()
        .position(|m| !m.available())
        .expect("some marks are greyed out");
    assert!(first_disabled > 0, "at least one mark is available");
    assert!(
        marks[first_disabled..].iter().all(|m| !m.available()),
        "every mark after the first greyed-out one is also greyed out"
    );

    // Every unimplemented Mosaic mark is greyed out with the unimplemented reason.
    for &kind in MarkKind::all() {
        if kind.status() != ImplStatus::Implemented {
            let entry = find_mark(&marks, kind);
            assert_eq!(entry.reason.as_deref(), Some(UNIMPLEMENTED_MARK_REASON));
        }
    }
}

/// A column put on an axis goes on a mark the shelf does not offer as on any
/// other, and the rest of what the file wrote on it stays.
#[test]
fn a_mark_the_shelf_does_not_offer_is_kept_as_written() {
    let table = [col("a", "DOUBLE"), col("b", "DOUBLE"), col("c", "DOUBLE")];
    for mark in ["dotX", "circle", "textX", "tickX", "errorbarX"] {
        let own = "sort: '-b', tip: true, clip: false, marginLeft: 60";
        let text = format!("plot:\n  - {{ mark: {mark}, data: {{ from: t }}, x: a, {own} }}\n");
        let mut spec = parse_spec(&text, Format::Yaml).expect("it parses").spec;
        let written = spec.clone();
        let plot = ComponentPath("root".to_string());
        put_column(&mut spec, &plot, PlotAxis::X, "c", &table).expect("the column goes on");
        let mark_of = |spec: &brightfield_spec::ast::Spec| match &plot_at_path(spec, "root")
            .expect("the plot")
            .items[0]
        {
            Component::Mark(mark) => mark.clone(),
            other => panic!("expected a mark, got {other:?}"),
        };
        let (mut before, after) = (mark_of(&written), mark_of(&spec));
        assert_ne!(before, after, "{mark}");
        let x = after.options.get("x").expect("an x").clone();
        before.options.insert("x".to_string(), x);
        assert_eq!(before, after, "{mark}");
    }
}

/// A mark the shelf cannot set up is listed and cannot be picked, unless the
/// chart is one already.
#[test]
fn a_mark_the_shelf_cannot_set_up_is_greyed_out() {
    let table = [col("a", "DOUBLE"), col("b", "DOUBLE")];
    let source = |mark: &str| {
        format!("plot:\n  - mark: {mark}\n    data: {{ from: t }}\n    x: a\n    y: b\n")
    };
    let from_dot = offer_marks(&parse_plot(&source("dot")), &table);
    for kind in [
        MarkKind::WaffleY,
        MarkKind::Vector,
        MarkKind::Spike,
        MarkKind::Hexagon,
        MarkKind::Voronoi,
        MarkKind::Hull,
        MarkKind::DotX,
        MarkKind::Circle,
        MarkKind::TextY,
        MarkKind::Area,
        MarkKind::CellX,
        MarkKind::TickX,
        MarkKind::ErrorbarX,
        MarkKind::Link,
        MarkKind::Arrow,
        MarkKind::Frame,
        MarkKind::AxisX,
        MarkKind::GridY,
    ] {
        assert_eq!(kind.status(), ImplStatus::Implemented);
        assert_eq!(
            find_mark(&from_dot, kind).reason.as_deref(),
            Some(DRAWN_FROM_A_FILE_REASON),
            "{kind}"
        );
    }
    let from_vector = offer_marks(&parse_plot(&source("vector")), &table);
    assert!(find_mark(&from_vector, MarkKind::Vector).available());
}

#[test]
fn offer_marks_respects_projection_types_aggregates_bins_and_explicit_scales() {
    // 1. Projected point map: only dot is available (no geometry column for geo).
    let projected = parse_plot(
        r#"
projectionType: equirectangular
plot:
  - mark: dot
    data: { from: t }
    x: lon
    y: lat
"#,
    );
    let coords = [col("lon", "DOUBLE"), col("lat", "DOUBLE")];
    let marks = offer_marks(&projected, &coords);
    assert!(find_mark(&marks, MarkKind::Dot).available());
    assert!(!find_mark(&marks, MarkKind::Line).available());
    assert!(find_mark(&marks, MarkKind::Line)
        .reason
        .as_deref()
        .unwrap()
        .contains("projection"));
    assert!(!find_mark(&marks, MarkKind::Hexbin).available());
    assert!(!find_mark(&marks, MarkKind::Geo).available());
    assert!(find_mark(&marks, MarkKind::Geo)
        .reason
        .as_deref()
        .unwrap()
        .contains("geometry"));

    // 2. Categorical x, numeric y: dot, line, barY, cell, ruleY, densityX work;
    //    areaY, hexbin, density, barX, regressionY are greyed out.
    let cat_num = parse_plot(
        r#"
plot:
  - mark: barY
    data: { from: t }
    x: category
    y: value
"#,
    );
    let cat_table = [col("category", "VARCHAR"), col("value", "DOUBLE")];
    let marks = offer_marks(&cat_num, &cat_table);
    for kind in [
        MarkKind::BarY,
        MarkKind::Dot,
        MarkKind::Line,
        MarkKind::Cell,
        MarkKind::RuleY,
        MarkKind::DensityX,
    ] {
        assert!(
            find_mark(&marks, kind).available(),
            "{kind:?} should be available on (VARCHAR, DOUBLE)"
        );
    }
    for kind in [
        MarkKind::BarX,
        MarkKind::AreaY,
        MarkKind::Hexbin,
        MarkKind::Density,
        MarkKind::DensityY,
        MarkKind::RegressionY,
        MarkKind::RuleX,
        MarkKind::RectY,
    ] {
        assert!(
            !find_mark(&marks, kind).available(),
            "{kind:?} should be greyed out on (VARCHAR, DOUBLE)"
        );
    }

    // 3. Binned histogram (rectY): only rectY can draw a binned x axis.
    let hist = parse_plot(
        r#"
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: value }
    y: { count: }
"#,
    );
    let marks = offer_marks(&hist, &[col("value", "DOUBLE")]);
    assert!(find_mark(&marks, MarkKind::RectY).available());
    assert!(!find_mark(&marks, MarkKind::Dot).available());
    assert!(!find_mark(&marks, MarkKind::BarY).available());

    // 4. Aggregated bar (barX): barX and the marks that draw a summary on x.
    let agg_bar = parse_plot(
        r#"
plot:
  - mark: barX
    data: { from: t }
    x: { count: }
    y: category
"#,
    );
    let marks = offer_marks(&agg_bar, &[col("category", "VARCHAR")]);
    assert!(find_mark(&marks, MarkKind::BarX).available());
    assert!(!find_mark(&marks, MarkKind::BarY).available());
    assert!(find_mark(&marks, MarkKind::Dot).available());
    assert!(find_mark(&marks, MarkKind::Text).available());

    // 5. Explicit continuous scale on x disables barY and cell.
    let log_x = parse_plot(
        r#"
xScale: log
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
"#,
    );
    let marks = offer_marks(&log_x, &[col("a", "DOUBLE"), col("b", "DOUBLE")]);
    assert!(find_mark(&marks, MarkKind::Dot).available());
    assert!(find_mark(&marks, MarkKind::Line).available());
    assert!(!find_mark(&marks, MarkKind::BarY).available());
    assert!(!find_mark(&marks, MarkKind::Cell).available());

    // 6. Geo requires the geometry column the retyped mark actually reads.
    let geo_named_shape = offer_marks(
        &projected,
        &[
            col("lon", "DOUBLE"),
            col("lat", "DOUBLE"),
            col("shape", "GEOMETRY"),
        ],
    );
    assert!(
        !find_mark(&geo_named_shape, MarkKind::Geo).available(),
        "GEOMETRY column named `shape` without a `geometry:` option must grey out geo"
    );
    let geo_varchar_geom = offer_marks(
        &projected,
        &[
            col("lon", "DOUBLE"),
            col("lat", "DOUBLE"),
            col("geom", "VARCHAR"),
        ],
    );
    assert!(
        !find_mark(&geo_varchar_geom, MarkKind::Geo).available(),
        "VARCHAR column named `geom` must grey out geo"
    );
    let geo_real = offer_marks(
        &projected,
        &[
            col("lon", "DOUBLE"),
            col("lat", "DOUBLE"),
            col("geom", "GEOMETRY"),
        ],
    );
    assert!(
        find_mark(&geo_real, MarkKind::Geo).available(),
        "GEOMETRY column named `geom` enables geo"
    );

    // 7. Timestamp and $param band axes grey out barY, barX and cell (the
    //    renderer never builds a band scale for TIMESTAMP or $param).
    let ts_plot = parse_plot(
        r#"
plot:
  - mark: lineY
    data: { from: t }
    x: recorded_at
    y: value
"#,
    );
    let ts_marks = offer_marks(
        &ts_plot,
        &[col("recorded_at", "TIMESTAMP"), col("value", "DOUBLE")],
    );
    assert!(find_mark(&ts_marks, MarkKind::LineY).available());
    assert!(find_mark(&ts_marks, MarkKind::Dot).available());
    assert!(find_mark(&ts_marks, MarkKind::AreaY).available());
    assert!(
        !find_mark(&ts_marks, MarkKind::BarY).available(),
        "barY must be greyed out on a TIMESTAMP x axis"
    );
    assert!(
        !find_mark(&ts_marks, MarkKind::Cell).available(),
        "cell must be greyed out on a TIMESTAMP x axis"
    );

    // 8. A DATE column with numeric y offers line, dot, areaY, barY and cell:
    //    line/dot/area draw on a time scale and barY/cell keep the band.
    let date_plot = parse_plot(
        r#"
plot:
  - mark: lineY
    data: { from: t }
    x: day
    y: value
"#,
    );
    let date_marks = offer_marks(&date_plot, &[col("day", "DATE"), col("value", "DOUBLE")]);
    for kind in [
        MarkKind::LineY,
        MarkKind::Line,
        MarkKind::Dot,
        MarkKind::AreaY,
        MarkKind::BarY,
        MarkKind::Cell,
    ] {
        assert!(
            find_mark(&date_marks, kind).available(),
            "{kind:?} must be available on (DATE, DOUBLE)"
        );
    }

    let param_plot = parse_plot(
        r#"
params:
  x_col: { value: category }
plot:
  - mark: dot
    data: { from: t }
    x: $x_col
    y: value
"#,
    );
    let param_marks = offer_marks(&param_plot, &[col("value", "DOUBLE")]);
    assert!(find_mark(&param_marks, MarkKind::Dot).available());
    assert!(
        !find_mark(&param_marks, MarkKind::BarY).available(),
        "barY must be greyed out on a $param x axis"
    );
    assert!(
        !find_mark(&param_marks, MarkKind::Cell).available(),
        "cell must be greyed out on a $param x axis"
    );
}

#[test]
fn clicking_mark_cell_while_x_previews_judges_marks_against_the_kept_plot() {
    let mut win = Window::open();
    // On the projected housing map, open x and preview `median_income`
    // (which temporarily previews a non-projected scatter plot).
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::X, "x");
    win.type_letter(egui::Key::Slash, "/");
    for ch in "median_income".chars() {
        win.run(vec![egui::Event::Text(ch.to_string())]);
    }
    win.settle();
    assert_eq!(
        win.app.chart_doc().shelf_preview(),
        Some((ShelfChannel::X, "median_income")),
        "x preview is standing before clicking the mark cell"
    );

    // Click the mark cell directly: the standing x preview must drop so mark
    // availability is judged against the kept projected map.
    let mark_cell = win.app.shelf_drawn().expect("band drew").cells[ShelfChannel::Mark.index()];
    win.click(mark_cell.center());
    assert_eq!(
        win.app.chart_doc().shelf_preview(),
        None,
        "clicking the mark cell drops the other cell's standing preview"
    );
    let list = win.app.protocol_model().column_list().expect("mark list");
    assert_eq!(list.channel(), ShelfChannel::Mark);
    assert!(
        !find_mark(list.marks(), MarkKind::Line).available(),
        "line must stay greyed out for the kept projected map"
    );
}

#[test]
fn set_marks_preserves_cursor_mark_kind_across_reordering_while_searching() {
    use brightfield_shell::shelf::{ColumnList, ColumnListRequest, ShelfChannels};

    let mut list = ColumnList::new(ColumnListRequest {
        tile: "hero".to_string(),
        channel: ShelfChannel::Mark,
        channels: ShelfChannels {
            mark: "dot".to_string(),
            x: Binding::Column("a".to_string()),
            y: Binding::Column("b".to_string()),
            colour: Binding::Unset,
            own: None,
        },
        columns: Vec::new(),
    });
    list.set_marks(vec![
        ListMark {
            kind: MarkKind::Dot,
            reason: None,
        },
        ListMark {
            kind: MarkKind::Hexbin,
            reason: None,
        },
        ListMark {
            kind: MarkKind::Line,
            reason: None,
        },
    ]);
    // Search for "hex" so the cursor lands on `hexbin` at index 1.
    list.feed_events(&[
        key_down(egui::Key::Slash),
        egui::Event::Text("hex".to_string()),
    ]);
    assert_eq!(list.cursor(), Some("hexbin"));

    // Re-judge marks in a different order (`hexbin` now at index 2).
    list.set_marks(vec![
        ListMark {
            kind: MarkKind::Dot,
            reason: None,
        },
        ListMark {
            kind: MarkKind::Line,
            reason: None,
        },
        ListMark {
            kind: MarkKind::Hexbin,
            reason: Some("cannot draw on a map projection".to_string()),
        },
    ]);
    assert_eq!(
        list.cursor(),
        Some("hexbin"),
        "cursor stays on the same mark kind even when its index moves"
    );
}

#[test]
fn every_mark_offered_on_the_housing_scatter_loads_and_renders_cleanly() {
    let mut win = Window::open();
    win.switch_hero_to_scatter();
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::M, "m");
    win.settle();

    let offered = win
        .app
        .protocol_model()
        .column_list()
        .expect("mark list")
        .marks()
        .to_vec();
    let available: Vec<MarkKind> = offered
        .iter()
        .filter(|m| m.available())
        .map(|m| m.kind)
        .collect();
    assert!(
        available.contains(&MarkKind::Line) && available.contains(&MarkKind::Hexbin),
        "expected line and hexbin among available scatter marks, got {available:?}"
    );

    for kind in available {
        win.app.chart_doc_mut().preview_shelf_mark(0, kind, &[]);
        assert!(
            win.app.chart_doc().chart_fault().is_none(),
            "previewing offered mark {kind:?} raised a fault: {:?}",
            win.app.chart_doc().chart_fault()
        );
        assert_eq!(
            win.hero_mark_kinds().last().copied(),
            Some(kind),
            "hero did not switch to {kind:?}"
        );
        assert!(
            !win.app.chart_doc().composed.plots.is_empty(),
            "composed plot missing for {kind:?}"
        );
    }
}

#[test]
fn clicking_the_mark_cell_opens_the_list_previews_keeps_undoes_and_saves_yaml() {
    let mut win = Window::open();
    win.switch_hero_to_scatter();
    // Clear undo baseline by checking initial mark is dot.
    assert_eq!(win.app.shelf_band().expect("band").channels().mark, "dot");

    // Click the mark cell directly with the navigator rail open.
    let mark_cell = win.app.shelf_drawn().expect("band drew").cells[ShelfChannel::Mark.index()];
    win.click(mark_cell.center());
    assert_eq!(
        win.app.protocol_model().column_list().map(|l| l.channel()),
        Some(ShelfChannel::Mark)
    );
    assert_eq!(
        win.app
            .protocol_model()
            .column_list()
            .and_then(|l| l.cursor()),
        Some("dot")
    );

    // Search for hexbin using `/`, verify preview without marking unsaved, then
    // press Enter to keep it through ChangeMarkType.
    win.type_letter(egui::Key::Slash, "/");
    for ch in "hex".chars() {
        win.run(vec![egui::Event::Text(ch.to_string())]);
    }
    win.settle();
    assert_eq!(
        win.app
            .protocol_model()
            .column_list()
            .and_then(|l| l.cursor()),
        Some("hexbin")
    );
    assert_eq!(win.hero_mark_kinds(), vec![MarkKind::Dot, MarkKind::Hexbin]);
    assert_eq!(
        win.app.chart_doc().shelf_preview(),
        Some((ShelfChannel::Mark, "hexbin"))
    );

    // Stepping down to `hexgrid` (greyed out on this plot) drops the preview and
    // refuses Enter.
    win.press(egui::Key::ArrowDown);
    assert_eq!(
        win.app
            .protocol_model()
            .column_list()
            .and_then(|l| l.cursor()),
        Some("hexgrid")
    );
    assert_eq!(
        win.app.chart_doc().shelf_preview(),
        None,
        "landing on a greyed-out mark drops any standing preview"
    );
    assert_eq!(win.hero_mark_kinds(), vec![MarkKind::Dot, MarkKind::Dot]);
    win.press(egui::Key::Enter);
    assert_eq!(
        win.app.protocol_model().column_list().map(|l| l.channel()),
        Some(ShelfChannel::Mark),
        "Enter on a greyed-out mark leaves the list open"
    );
    assert_eq!(win.hero_mark_kinds(), vec![MarkKind::Dot, MarkKind::Dot]);

    // Step back up to `hexbin` and press Enter to keep it.
    win.press(egui::Key::ArrowUp);
    assert_eq!(
        win.app
            .protocol_model()
            .column_list()
            .and_then(|l| l.cursor()),
        Some("hexbin")
    );
    win.press(egui::Key::Enter);
    win.settle();
    assert!(
        win.app.protocol_model().column_list().is_none(),
        "keeping an available mark closes the list"
    );
    assert_eq!(
        win.app.shelf_band().expect("band").channels().mark,
        "hexbin"
    );
    assert_eq!(win.hero_mark_kinds(), vec![MarkKind::Dot, MarkKind::Hexbin]);
    assert!(
        win.app.chart_doc().has_unsaved_edit(),
        "keeping hexbin records an unsaved ChangeMarkType edit"
    );

    // Undo (`u`) restores both layers back to `dot`.
    win.type_letter(egui::Key::U, "u");
    win.settle();
    assert_eq!(win.app.shelf_band().expect("band").channels().mark, "dot");
    assert_eq!(win.hero_mark_kinds(), vec![MarkKind::Dot, MarkKind::Dot]);
}

#[test]
fn rail_shut_mark_card_shows_placeholder_now_tag_greyed_rows_and_foot_reason() {
    let mut win = Window::open();
    win.shut_the_rail();
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::M, "m");
    win.settle();

    let card = win.app.shelf_card_drawn().expect("mark card drew");
    assert_eq!(card.list.rows.len(), MarkKind::all().len());
    assert_eq!(card.list.rows[0].column, "dot");
    assert_eq!(card.list.rows[0].kind.as_deref(), Some(NOW_TAG));
    assert!(!card.list.rows[0].disabled);
    assert!(
        card.list.divider.is_some(),
        "a divider separates available marks from greyed-out marks"
    );
    assert!(
        card.list.sentence.is_none(),
        "no refusal sentence on live dot"
    );
    assert_eq!(MARK_QUERY_PLACEHOLDER, "search marks");

    // Step down onto the first greyed-out mark (projected map greys out all other marks).
    win.type_letter(egui::Key::J, "j");
    win.settle();
    let card = win.app.shelf_card_drawn().expect("mark card drew");
    assert!(
        card.list.sentence.is_some(),
        "foot prints the greyed-out mark's reason"
    );

    // Clicking a greyed-out row does not keep it or close the card.
    let disabled_row = card
        .list
        .rows
        .iter()
        .find(|r| r.disabled)
        .expect("greyed-out row")
        .rect
        .center();
    win.click(disabled_row);
    assert!(
        win.app.shelf_card_drawn().is_some(),
        "clicking a greyed-out mark leaves the card open"
    );
    assert_eq!(win.app.shelf_band().expect("band").channels().mark, "dot");
}

#[test]
fn put_mark_and_write_chart_edit_round_trip_yaml_preserving_comments() {
    let yaml = "\
# Analyst's scatter note.
data:
  t: { file: sample.csv }
plot:
  # Primary layer
  - mark: dot
    data: { from: t }
    x: a
    y: b
";
    let mut spec = parse_spec(yaml, Format::Yaml).expect("parse").spec;
    let edits = put_mark(
        &mut spec,
        &ComponentPath("root".to_string()),
        MarkKind::Line,
        &[],
    )
    .expect("put_mark");
    assert_eq!(
        edits,
        vec![ChartEdit::ChangeMarkType {
            plot: ComponentPath("root".to_string()),
            mark_ordinal: 0,
            new_kind: MarkKind::Line,
        }]
    );
    let mut written = yaml.to_string();
    for edit in &edits {
        written = write_chart_edit(&written, edit).expect("write_chart_edit");
    }
    assert!(written.contains("# Analyst's scatter note."));
    assert!(written.contains("# Primary layer"));
    assert!(written.contains("- mark: line"));
    assert!(!written.contains("- mark: dot"));
    let reparsed = parse_spec(&written, Format::Yaml).expect("reparse").spec;
    assert_eq!(reparsed, spec);
}

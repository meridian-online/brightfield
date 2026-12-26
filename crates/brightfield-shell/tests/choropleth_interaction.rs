//! **A choropleth takes part in the page's crossfilter**: a click on a country
//! selects that country's rows for the other plots, by the analyst's own
//! column; a toggle on another plot narrows the map; a second click and Esc
//! let go; and a pointer resting on a country reads its name and value.
//!
//! Driven through the window as `start_interaction.rs` drives a brush: real
//! pointer and key events on a headless window, over a Protocol whose
//! choropleth was chosen as the Chart editor chooses one. The page is that
//! choropleth beside a ranked bar of the same column.

use crate::support::orders_protocol;

use std::path::Path;

use crate::support::harness::button;
use brightfield_engine::SqlPredicate;
use brightfield_render::scale::Scale;
use brightfield_shell::chart_kinds::choose_choropleth;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_sql::ir::ScalarValue;
use orders_protocol::{order_columns, orders, page, runner};

/// The map's plot, and the bar's.
const MAP: usize = 0;
const BAR: usize = 1;

/// A window over a choropleth of the orders by country and its bar, with a
/// single `egui::Context` for its whole life, as `start_interaction.rs` keeps
/// one: egui resolves a pointer event against widget ids registered on a
/// previous frame.
struct Window {
    _keep: Option<orders_protocol::TempDir>,
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    fn open(name: &str) -> Self {
        let (keep, dir) = orders(name);
        let choice = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
            .expect("the choropleth is chosen");
        let spec = page(&dir, &choice.block);
        let win = Self::over(&spec, Some(&dir), Some(keep));
        assert!(
            win.app.chart_doc().composed.plots[MAP].shapes.is_some(),
            "the map's plot carries the shapes it drew"
        );
        win
    }

    /// A window over `spec`, its relative sources and model read from `dir`.
    fn over(spec: &str, dir: Option<&Path>, keep: Option<orders_protocol::TempDir>) -> Self {
        let mut live = LiveDashboard::load_str(spec, dir)
            .unwrap_or_else(|e| panic!("the page loads: {e}\n{spec}"));
        let composed = live.present().expect("the page composes");
        let mut boot = Boot::charts(composed);
        boot.live = Some(live);
        let mut win = Self {
            _keep: keep,
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
        };
        win.settle();
        win
    }

    /// The advisories the window holds over its picture.
    fn advisories(&self) -> Vec<String> {
        self.app
            .chart_doc()
            .composed
            .diagnostics
            .advisory()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// The lines of the readout on screen.
    fn readout(&self) -> Vec<String> {
        self.app
            .chart_doc()
            .hover_readout
            .as_ref()
            .map(|r| r.lines.clone())
            .unwrap_or_default()
    }

    fn run(&mut self, frames: Vec<Vec<egui::Event>>) {
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        }
    }

    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new()]);
    }

    /// Page-local `(x, y)` in window coordinates.
    fn window_point(&self, x: f64, y: f64) -> egui::Pos2 {
        let raster = self
            .app
            .chart_doc()
            .raster_rect
            .expect("a settled frame presented the raster");
        egui::pos2(raster.min.x + x as f32, raster.min.y + y as f32)
    }

    /// Where the map draws the longitude and latitude `(lon, lat)`, through its
    /// own scales: the plate carrée the choropleth draws in has `u = lon` and
    /// `v = lat`.
    fn on_map(&self, lon: f64, lat: f64) -> egui::Pos2 {
        let plot = &self.app.chart_doc().composed.plots[MAP];
        let x = plot.scales.get(brightfield_render::channel::Channel::X);
        let y = plot.scales.get(brightfield_render::channel::Channel::Y);
        let (x, y) = (
            x.expect("the map has an x scale").map_f64(lon),
            y.expect("the map has a y scale").map_f64(lat),
        );
        self.window_point(plot.rect.x + x, plot.rect.y + y)
    }

    /// The middle of the bar's band for `category`, halfway across its data
    /// area.
    fn on_bar(&self, category: &str) -> egui::Pos2 {
        let plot = &self.app.chart_doc().composed.plots[BAR];
        let Some(Scale::Band {
            categories,
            range_start,
            range_end,
            ..
        }) = plot.scales.get(brightfield_render::channel::Channel::Y)
        else {
            panic!("the bar's y axis is a band of countries");
        };
        let i = categories
            .iter()
            .position(|c| c == category)
            .unwrap_or_else(|| panic!("{category} is a bar: {categories:?}"));
        let slot = (range_end - range_start) / categories.len() as f64;
        let y = range_start + slot * (i as f64 + 0.5);
        let area = plot.data_area();
        self.window_point(area.x + area.width / 2.0, plot.rect.y + y)
    }

    /// A press and a release at `at`, a frame apart: a click.
    fn click(&mut self, at: egui::Pos2) {
        self.run(vec![vec![egui::Event::PointerMoved(at), button(at, true)]]);
        self.run(vec![vec![button(at, false)]]);
        self.settle();
    }

    /// The pointer moved to `at` and left there for two frames, which is how a
    /// hover is read.
    fn rest(&mut self, at: egui::Pos2) {
        self.run(vec![vec![egui::Event::PointerMoved(at)]]);
        self.settle();
    }

    fn press_escape(&mut self) {
        self.run(vec![vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]]);
        self.settle();
    }

    /// The clauses the page's selections hold.
    fn clauses(&self) -> Vec<(String, SqlPredicate)> {
        self.app
            .chart_doc()
            .live_dashboard()
            .expect("a live window")
            .selection_clauses()
    }

    /// The value the map fills the country with the three-letter code `code`
    /// by, as it was drawn.
    fn map_value(&self, code: &str) -> Option<f64> {
        let shapes = self.app.chart_doc().composed.plots[MAP]
            .shapes
            .as_ref()
            .expect("the map's shapes");
        let row = shapes
            .keys
            .iter()
            .position(|k| k.as_deref() == Some(code))
            .unwrap_or_else(|| panic!("{code} is drawn"));
        shapes.values[row]
    }

    /// The bars the bar plot draws, by country.
    fn bars(&self) -> Vec<String> {
        match self.app.chart_doc().composed.plots[BAR]
            .scales
            .get(brightfield_render::channel::Channel::Y)
        {
            Some(Scale::Band { categories, .. }) => categories.clone(),
            _ => Vec::new(),
        }
    }
}

/// The text values of the point clause over `column` in a predicate tree,
/// sorted. Walked rather than matched at the root, since how a selection wraps
/// its contributors' clauses is the selection compiler's business.
fn point_values(predicate: &SqlPredicate, column: &str) -> Option<Vec<String>> {
    match predicate {
        SqlPredicate::And(parts) | SqlPredicate::Or(parts) => {
            parts.iter().find_map(|p| point_values(p, column))
        }
        SqlPredicate::Point {
            column: c, values, ..
        } if c == column => {
            let mut out: Vec<String> = values
                .iter()
                .map(|v| match v {
                    ScalarValue::Text(t) => t.clone(),
                    other => format!("{other:?}"),
                })
                .collect();
            out.sort();
            Some(out)
        }
        _ => None,
    }
}

/// Great Britain, inside its coast on the 1:110m outline.
const BRITAIN: (f64, f64) = (-1.5, 52.5);
/// France, inside its borders.
const FRANCE: (f64, f64) = (2.5, 46.5);

/// **A click on the United Kingdom selects the rows of both its spellings**,
/// by the analyst's own column: the rows say "UK" and "United Kingdom", both
/// match one country, and the bar over the orders keeps both of them and
/// nothing else. The map is not filtered by its own click.
#[test]
fn a_click_selects_every_spelling_of_the_country() {
    let mut win = Window::open("click");
    assert!(win.clauses().is_empty(), "nothing is selected at first");
    assert_eq!(
        win.advisories(),
        Vec::<String>::new(),
        "a keyed choropleth's click selects, so nothing is said about it"
    );
    let before = win.map_value("FRA");
    assert_eq!(before, Some(2.0), "two orders from France");

    win.click(win.on_map(BRITAIN.0, BRITAIN.1));

    let clauses = win.clauses();
    let [(name, clause)] = clauses.as_slice() else {
        panic!("one clause is held: {clauses:?}");
    };
    assert_eq!(name, "sel");
    assert_eq!(
        point_values(clause, "\"country\""),
        Some(vec!["UK".to_string(), "United Kingdom".to_string()]),
        "{clause:?}"
    );
    let mut bars = win.bars();
    bars.sort();
    assert_eq!(bars, ["UK", "United Kingdom"], "the bar narrows to them");
    assert_eq!(
        win.map_value("FRA"),
        before,
        "the map is not filtered by its own click"
    );

    // A click off every country, in the sea, selects nothing new.
    win.click(win.on_map(-30.0, 30.0));
    assert_eq!(win.clauses().len(), 1, "a click on the sea leaves it");
}

/// **A country toggled on the bar recolours the map**: the map's layer reads
/// the selection, so only France keeps a value, and the United Kingdom, which
/// had two orders, draws as a country with none.
#[test]
fn a_bar_toggle_recolours_the_map() {
    let mut win = Window::open("bar");
    assert_eq!(win.map_value("GBR"), Some(2.0), "two orders from the UK");

    win.click(win.on_bar("France"));

    let clauses = win.clauses();
    assert_eq!(clauses.len(), 1, "{clauses:?}");
    assert_eq!(
        point_values(&clauses[0].1, "\"country\""),
        Some(vec!["France".to_string()])
    );
    assert_eq!(win.map_value("FRA"), Some(2.0));
    assert_eq!(win.map_value("GBR"), None, "the UK has no rows under it");
    assert_eq!(win.map_value("ESP"), None);
}

/// **A second click on the country clears it, and so does Esc.**
#[test]
fn a_second_click_and_escape_clear_it() {
    let mut win = Window::open("clear");
    let britain = win.on_map(BRITAIN.0, BRITAIN.1);

    win.click(britain);
    assert_eq!(win.clauses().len(), 1);
    win.click(britain);
    assert!(
        win.clauses().is_empty(),
        "the second click lets go: {:?}",
        win.clauses()
    );
    assert_eq!(win.bars().len(), 5, "every bar is back");

    win.click(britain);
    assert_eq!(win.clauses().len(), 1);
    win.press_escape();
    assert!(win.clauses().is_empty(), "Esc lets go: {:?}", win.clauses());
}

/// **A pointer resting on France reads its name and its value.**
#[test]
fn the_tip_names_the_country_and_its_value() {
    let mut win = Window::open("tip");
    win.rest(win.on_map(FRANCE.0, FRANCE.1));
    let lines = win
        .app
        .chart_doc()
        .hover_readout
        .as_ref()
        .map(|r| r.lines.clone())
        .unwrap_or_default();
    assert_eq!(lines, ["France", "count: 2"]);

    // A country with no rows says so.
    win.rest(win.on_map(10.0, 51.0));
    let lines = win
        .app
        .chart_doc()
        .hover_readout
        .as_ref()
        .map(|r| r.lines.clone())
        .unwrap_or_default();
    assert_eq!(lines, ["Germany", "count: no rows"]);
}

/// A square of land drawn from an inline table of its own, filled in a colour,
/// with a tip and a toggle: a map no Protocol's model keys.
const UNKEYED_MAP: &str = r#"params:
  sel: { select: crossfilter }
data:
  shapes:
    - { name: Square, geom: '{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}' }
plot:
  - mark: geo
    data: { from: shapes }
    fill: steelblue
    tip: true
  - select: toggle
    as: $sel
"#;

/// **A toggle on a map no model keys is named**, since a click on it can
/// select no rows: the window says `toggle` does nothing there, as the parser
/// says it of a toggle on any other plot. And a click selects nothing.
#[test]
fn a_toggle_on_an_unkeyed_map_is_named() {
    let mut win = Window::over(UNKEYED_MAP, None, None);
    let advisories = win.advisories();
    assert!(
        advisories.iter().any(|a| a.contains("toggle")),
        "{advisories:?}"
    );
    win.click(win.on_map(5.0, 5.0));
    assert!(win.clauses().is_empty(), "{:?}", win.clauses());
}

/// **A layer filled in a colour tips only the shape's name**: its fill reads
/// no column, so there is no value to show beside it.
#[test]
fn a_colour_filled_layer_tips_only_the_name() {
    let mut win = Window::over(UNKEYED_MAP, None, None);
    win.rest(win.on_map(5.0, 5.0));
    assert_eq!(win.readout(), ["Square"]);
}

/// Rewrite a choropleth block so its data layer names its table through
/// `params: { data: <table_name> }` and `from: $data`.
fn parameterise_table(block: &str, table: &str) -> String {
    let with_param = block.replacen("params:\n", &format!("params:\n  data: {table}\n"), 1);
    let quoted = format!("from: '{table}'");
    let unquoted = format!("from: {table}");
    let out = if with_param.contains(&quoted) {
        with_param.replacen(&quoted, "from: $data", 1)
    } else {
        with_param.replacen(&unquoted, "from: $data", 1)
    };
    assert!(
        out.contains("from: $data") && out.contains(&format!("  data: {table}\n")),
        "fixture check: block was rewritten to read through $data:\n{out}"
    );
    out
}

/// **A choropleth naming its table through a `$param` matches the direct one**:
/// `ShapeLayer::table`, `ShapeLayer::key`, `ShapeLayer::keys`, and the
/// unmatched-rows note agree, no dead-toggle advisory appears, clicking Great
/// Britain selects both spellings of the UK, and switching `$data` at runtime
/// updates the resolved table and key.
#[test]
fn a_choropleth_naming_its_table_through_a_parameter_matches_the_direct_one() {
    let (_keep, dir) = orders("param-table");
    let choice = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
        .expect("the choropleth is chosen");

    let direct_spec = page(&dir, &choice.block);
    let param_block = parameterise_table(&choice.block, &choice.join.step);
    let param_spec = page(&dir, &param_block);

    let direct = Window::over(&direct_spec, Some(&dir), None);
    let mut param = Window::over(&param_spec, Some(&dir), None);

    let direct_shapes = direct.app.chart_doc().composed.plots[MAP]
        .shapes
        .as_ref()
        .expect("direct map shapes");
    let param_shapes = param.app.chart_doc().composed.plots[MAP]
        .shapes
        .as_ref()
        .expect("parameterised map shapes");

    assert_eq!(param_shapes.table, Some(choice.join.step.clone()));
    assert_eq!(param_shapes.table, direct_shapes.table);
    assert!(param_shapes.key.is_some(), "keyed through the model");
    assert_eq!(param_shapes.key, direct_shapes.key);
    assert_eq!(param_shapes.keys, direct_shapes.keys);
    assert!(
        param_shapes.unmatched_note().is_some(),
        "orders fixture has an unmatched country"
    );
    assert_eq!(param_shapes.unmatched, direct_shapes.unmatched);
    assert_eq!(
        param_shapes.unmatched_note(),
        direct_shapes.unmatched_note()
    );
    assert_eq!(
        param.advisories(),
        Vec::<String>::new(),
        "a keyed choropleth over $data selects, so toggle earns no advisory"
    );

    // Clicking Great Britain selects both spellings of the UK and narrows the bar.
    param.click(param.on_map(BRITAIN.0, BRITAIN.1));
    let clauses = param.clauses();
    let [(name, clause)] = clauses.as_slice() else {
        panic!("one clause is held: {clauses:?}");
    };
    assert_eq!(name, "sel");
    assert_eq!(
        point_values(clause, "\"country\""),
        Some(vec!["UK".to_string(), "United Kingdom".to_string()]),
        "{clause:?}"
    );
    let mut bars = param.bars();
    bars.sort();
    assert_eq!(bars, ["UK", "United Kingdom"]);

    // Switching `$data` at runtime updates `ShapeLayer::table` and `ShapeLayer::key`
    // via `Session::table_read`, not just the initial `spec.params`.
    let switch_spec = param_spec.replacen(
        "data:\n",
        "data:\n  shapes:\n    - { name: Square, iso_a3: SQR, geom: '{\"type\":\"Polygon\",\"coordinates\":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}' }\n",
        1,
    );
    let mut live = LiveDashboard::load_str(&switch_spec, Some(&dir)).expect("loads");
    let first = live.present().expect("first present");
    let first_shapes = first.plots[MAP].shapes.as_ref().expect("first shapes");
    assert_eq!(first_shapes.table.as_deref(), Some("orders_countries"));
    assert!(first_shapes.key.is_some());

    let switched = live
        .apply(brightfield_engine::coordinator::Interaction::SetParam {
            name: "data".to_string(),
            value: brightfield_spec::ast::SpecValue::String("shapes".to_string()),
        })
        .expect("re-presents after $data switches to an unkeyed table");
    let switched_shapes = switched.plots[MAP]
        .shapes
        .as_ref()
        .expect("switched shapes");
    assert_eq!(switched_shapes.table.as_deref(), Some("shapes"));
    assert_eq!(switched_shapes.key, None);

    let back = live
        .apply(brightfield_engine::coordinator::Interaction::SetParam {
            name: "data".to_string(),
            value: brightfield_spec::ast::SpecValue::String("orders_countries".to_string()),
        })
        .expect("re-presents after $data switches back to the keyed table");
    let back_shapes = back.plots[MAP].shapes.as_ref().expect("back shapes");
    assert_eq!(back_shapes.table.as_deref(), Some("orders_countries"));
    assert_eq!(back_shapes.key, first_shapes.key);
    assert_eq!(back_shapes.unmatched, first_shapes.unmatched);
}

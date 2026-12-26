//! **The choropleth kind**: offered for a table with a column of countries, and,
//! once chosen, written into the Protocol as the countries and a join step
//! before a plain-Mosaic world map is built over the join.
//!
//! The runner is the `brightfield-shell` binary cargo built for this suite,
//! which becomes `arc` under the runner variable. The bundled countries are
//! read from the Protocol's own folder, so a run needs no network.

use crate::support::orders_protocol;

use std::path::{Path, PathBuf};

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::{SemanticType, SqlPredicate, Unmatched};
use brightfield_shell::boundaries::{
    add_countries, geometry_keys_in, undo, Added, CountryForm, COUNTRIES, COUNTRY_NAMES,
};
use brightfield_shell::chart_kinds::{self, choose_choropleth, choropleth_offer};
use brightfield_shell::design::Mode;
use brightfield_shell::operation::record_sql;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::run::arc_with_args;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::{parse_spec, Format};
use brightfield_sql::ir::ScalarValue;
use orders_protocol::{column, order_columns, orders, orders_from, page, query, runner, TempDir};

fn step_names(dir: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join("arcform.yaml")).expect("the manifest reads");
    brightfield_protocol::parse_manifest_str(&text)
        .expect("the manifest parses")
        .steps
        .into_iter()
        .map(|s| s.name)
        .collect()
}

fn model_text(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("model.ossie.yaml")).ok()
}

#[test]
fn offered_for_a_country_name_column() {
    let dir = PathBuf::from("/tmp/a-protocol");
    let offer = choropleth_offer(&order_columns(), Some(&dir)).expect("a column of countries");
    assert_eq!(offer.column, "country");
    assert_eq!(offer.form, CountryForm::Name);
    assert_eq!(offer.rule, "name");
    assert_eq!(offer.greyed, None);
    assert!(
        offer.description.contains("by name"),
        "a column of names says so: {}",
        offer.description
    );

    // A FineType label finds the column whatever it is called.
    let mut labelled = order_columns();
    labelled[1].name = "land".to_string();
    labelled[1].semantic = SemanticType::Labelled {
        label: "geography.location.country".to_string(),
        confidence: 0.9,
        check: brightfield_engine::ValueCheck::NoConstraint,
    };
    let offer = choropleth_offer(&labelled, Some(&dir)).expect("a labelled column");
    assert_eq!(
        (offer.column.as_str(), offer.form, offer.rule),
        ("land", CountryForm::Name, "label")
    );

    // Over a Protocol no form can add a step to, such as a shared start's, it is greyed with the
    // forms' own sentence.
    let greyed = choropleth_offer(&order_columns(), None).expect("still offered");
    assert_eq!(
        greyed.greyed.as_deref(),
        Some("A choropleth needs a Protocol of your own. Open a data file or a folder.")
    );
    assert!(
        choose_choropleth(&runner(), None, "orders", &order_columns(), None).is_err(),
        "a greyed offer is not chosen"
    );
}

#[test]
fn offered_for_an_iso3_column_by_name() {
    let dir = PathBuf::from("/tmp/a-protocol");
    let columns = vec![column("ISO3", "VARCHAR"), column("visits", "BIGINT")];
    let offer = choropleth_offer(&columns, Some(&dir)).expect("an iso3 column");
    assert_eq!(
        (offer.column.as_str(), offer.form, offer.rule),
        ("ISO3", CountryForm::Alpha3, "name")
    );
    assert!(
        !offer.description.contains("by name"),
        "{}",
        offer.description
    );

    // `country_code` reads as two letters from a profile, which holds no values of a text
    // column; `a_country_code_of_three_letters_joins_as_three_letter_codes` reads its values.
    let code = column("country_code", "VARCHAR");
    assert_eq!(
        choropleth_offer(std::slice::from_ref(&code), Some(&dir)).map(|o| o.form),
        Some(CountryForm::Alpha2)
    );
}

/// **A `country_code` column whose values are three letters is joined as three-letter codes**,
/// read from the table's values once it is made, since a profile holds no values for text.
#[test]
fn a_country_code_of_three_letters_joins_as_three_letter_codes() {
    let keep = TempDir::new("alpha3");
    let out = arc_with_args(&runner(), &keep.0, &["init", "visits"]);
    assert!(out.succeeded, "arc init: {}", out.stderr);
    let dir = keep.0.join("visits");
    record_sql(
        &runner(),
        &dir,
        "SELECT * FROM (VALUES (1, 'FRA'), (2, ' gbr '), (3, 'ESP'), (4, NULL), (5, '')) \
         AS v(id, country_code)",
        "visits",
    )
    .expect("the visits step");
    let columns = vec![column("id", "INTEGER"), column("country_code", "VARCHAR")];
    let choice = choose_choropleth(&runner(), Some(&dir), "visits", &columns, None)
        .expect("the choropleth is chosen");
    assert_eq!(choice.join.step, "visits_countries");
    assert_eq!(
        query(&dir, "SELECT iso_a3 FROM visits_countries ORDER BY id"),
        [
            serde_json::json!(["FRA"]),
            serde_json::json!(["GBR"]),
            serde_json::json!(["ESP"]),
            serde_json::json!([null]),
            serde_json::json!([null]),
        ],
        "every three-letter code matches its country"
    );

    // A column of two-letter codes under the same name still joins as two-letter codes.
    let keep = TempDir::new("alpha2");
    let out = arc_with_args(&runner(), &keep.0, &["init", "visits"]);
    assert!(out.succeeded, "arc init: {}", out.stderr);
    let dir = keep.0.join("visits");
    record_sql(
        &runner(),
        &dir,
        "SELECT * FROM (VALUES (1, 'FR'), (2, 'GB')) AS v(id, country_code)",
        "visits",
    )
    .expect("the visits step");
    choose_choropleth(&runner(), Some(&dir), "visits", &columns, None).expect("chosen");
    assert_eq!(
        query(&dir, "SELECT iso_a3 FROM visits_countries ORDER BY id"),
        [serde_json::json!(["FRA"]), serde_json::json!(["GBR"])]
    );
}

#[test]
fn not_offered_without_a_country_column() {
    let dir = PathBuf::from("/tmp/a-protocol");
    let columns = vec![
        column("city", "VARCHAR"),
        column("amount", "DOUBLE"),
        column("countryside", "VARCHAR"),
    ];
    assert_eq!(choropleth_offer(&columns, Some(&dir)), None);
    // A number named `country` holds no countries.
    assert_eq!(
        choropleth_offer(&[column("country", "INTEGER")], Some(&dir)),
        None
    );
    // And the registry never offers it for a column by its type alone.
    let fields = chart_kinds::fields_of(&order_columns());
    assert!(
        !chart_kinds::registry()
            .applicable(&fields)
            .contains(&chart_kinds::CHOROPLETH),
        "{fields:?}"
    );
}

/// The attributes Mosaic's own vocabulary gives a mark, an interactor and a plot that this map
/// writes. A key outside it would be one another Mosaic reader does not draw.
const MOSAIC_KEYS: &[&str] = &[
    "mark",
    "data",
    "from",
    "filter",
    "filterBy",
    "fill",
    "stroke",
    "strokeWidth",
    "tip",
    "geometry",
    "count",
    "sum",
    "select",
    "as",
    "plot",
    "colorScheme",
    "colorScale",
    "projectionType",
    "legend",
    "title",
    "hconcat",
    "params",
    "sel",
];

/// Every mapping key in `value`, at any depth.
fn keys(value: &serde_yaml::Value, out: &mut Vec<String>) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            for (k, v) in map {
                if let Some(k) = k.as_str() {
                    out.push(k.to_string());
                }
                keys(v, out);
            }
        }
        serde_yaml::Value::Sequence(items) => items.iter().for_each(|v| keys(v, out)),
        _ => {}
    }
}

#[test]
fn choosing_it_writes_the_sources_the_join_and_a_plain_mosaic_plot() {
    let (_keep, dir) = orders("choose");
    let choice = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
        .expect("the choropleth is chosen, the Protocol run first since orders was not made");

    assert_eq!(
        step_names(&dir),
        ["orders", COUNTRIES, COUNTRY_NAMES, "orders_countries"]
    );
    assert_eq!(
        choice.written.steps,
        [COUNTRIES, COUNTRY_NAMES, "orders_countries"]
    );
    assert_eq!(choice.join.step, "orders_countries");
    let keys_in_model = geometry_keys_in(&dir);
    let key = keys_in_model
        .get("orders_countries")
        .expect("the model says the join takes its outlines from the countries");
    assert_eq!(
        (key.key.as_str(), key.shapes.as_str()),
        ("iso_a3", COUNTRIES)
    );
    // The join is made, so the map has rows to draw: every row survives it.
    assert_eq!(
        query(&dir, "SELECT count(*) FROM orders_countries"),
        [serde_json::json!([6])]
    );

    let block = &choice.block;
    let source = format!("data:\n  orders: []\n{block}");
    let parsed = parse_spec(&source, Format::Yaml)
        .unwrap_or_else(|e| panic!("the block parses: {e}\n{source}"));
    // The geo layer's `tip` and the plot's `select: toggle` are both read, so the block parses
    // without a warning.
    assert!(parsed.warnings.is_empty(), "{:?}\n{block}", parsed.warnings);

    let yaml: serde_yaml::Value = serde_yaml::from_str(block).expect("the block is YAML");
    let mut found = Vec::new();
    keys(&yaml, &mut found);
    let outside: Vec<&String> = found
        .iter()
        .filter(|k| !MOSAIC_KEYS.contains(&k.as_str()))
        .collect();
    assert!(
        outside.is_empty(),
        "keys outside Mosaic: {outside:?}\n{block}"
    );

    let plots = brightfield_spec::layout::collect_plot_nodes(&parsed.spec);
    assert_eq!(plots.len(), 1, "one plot\n{block}");
    let layers = &yaml["hconcat"][0]["plot"];
    assert_eq!(layers[0]["mark"], "geo");
    assert_eq!(
        layers[0]["data"]["from"], COUNTRIES,
        "the countries are the first layer, and in the spec's data for the keyed lowering"
    );
    assert_eq!(layers[1]["mark"], "geo");
    assert_eq!(layers[1]["data"]["from"], "orders_countries");
    assert_eq!(layers[1]["data"]["filterBy"], "$sel");
    assert_eq!(
        layers[1]["data"]["filter"], "iso_a3 <> 'ATA'",
        "the backdrop's filter, which the keyed lowering applies to the shapes too"
    );
    assert!(
        layers[1]["fill"]
            .as_mapping()
            .is_some_and(|m| m.contains_key("count")),
        "{block}"
    );
    assert_eq!(layers[1]["stroke"], "var(--plot-background)");
    assert_eq!(layers[1]["strokeWidth"], 0.5);
    assert_eq!(layers[1]["tip"], true);
    assert!(layers[1].get("geometry").is_none(), "the default geometry");
    assert_eq!(layers[2]["select"], "toggle");
    assert_eq!(layers[2]["as"], "$sel");
    assert_eq!(
        layers[3]["legend"], "color",
        "the map names what its shades stand for\n{block}"
    );
    let plot = &yaml["hconcat"][0];
    assert_eq!(
        plot["title"], "Rows by country",
        "the map says what it counts\n{block}"
    );
    assert_eq!(plot["colorScheme"], "blues");
    assert_eq!(plot["colorScale"], "linear");
    assert_eq!(plot["projectionType"], "equirectangular");

    // A measure is summed.
    let summed = choose_choropleth(
        &runner(),
        Some(&dir),
        "orders",
        &order_columns(),
        Some("amount"),
    )
    .expect("summed");
    assert!(
        summed.block.contains("fill: { sum: 'amount' }"),
        "{}",
        summed.block
    );
    assert!(
        summed.block.contains("title: 'amount by country'"),
        "a summed map's title names its measure\n{}",
        summed.block
    );
    assert!(
        choose_choropleth(
            &runner(),
            Some(&dir),
            "orders",
            &order_columns(),
            Some("country")
        )
        .is_err(),
        "a column of names is not summed"
    );
}

#[test]
fn a_second_choropleth_reuses_the_sources_and_the_join() {
    let (_keep, dir) = orders("twice");
    let first = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
        .expect("the first");
    let steps = step_names(&dir);
    let model = model_text(&dir);

    let second = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
        .expect("the second");
    assert!(second.written.is_empty(), "{:?}", second.written);
    assert_eq!(second.join, first.join);
    assert_eq!(step_names(&dir), steps, "no step is added twice");
    assert_eq!(model_text(&dir), model, "the relationship is written once");

    // A point map after the choropleth finds the countries there.
    assert_eq!(
        add_countries(&runner(), &dir).expect("the countries"),
        Added::AlreadyThere
    );
    assert_eq!(step_names(&dir), steps);
}

#[test]
fn undo_removes_what_it_wrote() {
    let (_keep, dir) = orders("undo");
    let steps = step_names(&dir);
    let model = model_text(&dir);

    let first = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
        .expect("the first");
    let after_first = (step_names(&dir), model_text(&dir));
    let second = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
        .expect("the second");

    // The second wrote nothing, so taking it back leaves the first's work.
    undo(&runner(), &dir, &second.written).expect("the second is taken back");
    assert_eq!((step_names(&dir), model_text(&dir)), after_first);

    // The first is taken back whole: the join, the sources it added, the relationship, and the
    // copies of the bundled files.
    undo(&runner(), &dir, &first.written).expect("the first is taken back");
    assert_eq!(step_names(&dir), steps);
    assert_eq!(model_text(&dir), model);
    assert!(
        geometry_keys_in(&dir).is_empty(),
        "the model names no relationship to the countries"
    );
    assert!(
        !dir.join("data").join("boundaries").exists(),
        "the bundled copies are gone"
    );

    // With the countries already there, the undo of a choice takes back only the join.
    add_countries(&runner(), &dir).expect("the countries");
    let with_countries = step_names(&dir);
    let third = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
        .expect("the third");
    assert_eq!(third.written.steps, ["orders_countries"]);
    undo(&runner(), &dir, &third.written).expect("the third is taken back");
    assert_eq!(step_names(&dir), with_countries);
    assert!(dir.join("data").join("boundaries").exists());
}

/// **A choropleth whose join lost its relationship says so.** The join holds each order's code and
/// no outline, so with the relationship taken out of the model the map has nothing to draw its
/// countries from, and its fault names the missing relationship rather than a missing column.
#[test]
fn a_choropleth_whose_join_lost_its_relationship_says_so() {
    let (_keep, dir) = orders("lost-relationship");
    let choice = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
        .expect("the choropleth is chosen");
    let path = dir.join("model.ossie.yaml");
    let mut model = brightfield_ossie::read(&std::fs::read_to_string(&path).expect("a model"))
        .expect("the model reads");
    model.relationships.clear();
    std::fs::write(&path, brightfield_ossie::write(&model)).expect("the model writes");
    assert!(geometry_keys_in(&dir).is_empty(), "fixture check: no key");

    let spec = page(&dir, &choice.block);
    let mut live =
        LiveDashboard::load_str(&spec, Some(&dir)).unwrap_or_else(|e| panic!("{e}\n{spec}"));
    let composed = live.present().expect("the countries behind still draw");
    let faults: Vec<&str> = composed
        .mark_faults
        .iter()
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(
        faults[0].contains("orders_countries")
            && faults[0].contains("records no relationship from orders_countries"),
        "{faults:?}"
    );

    // The banner says Brightfield's sentence whole, the way to mend it
    // included, and stays inside a small window.
    let mut boot = Boot::charts(composed);
    boot.live = Some(live);
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let mut out = None;
    for _ in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        out = Some(ctx.run_ui(raw, |ui| app.draw(ui)));
    }
    let body = app
        .notifications()
        .iter()
        .find(|n| n.title.contains("Could not load data"))
        .and_then(|n| n.body.clone())
        .expect("the map's fault is raised");
    assert!(body.contains("choose the choropleth again"), "{body}");
    let mut bottom = f32::MIN;
    for clipped in &out.expect("a frame ran").shapes {
        if let egui::epaint::Shape::Text(text) = &clipped.shape {
            if body.contains(text.galley.text()) || text.galley.text().contains("refused") {
                bottom = bottom.max(text.visual_bounding_rect().bottom());
            }
        }
    }
    assert!(bottom > f32::MIN, "the banner drew no text");
    assert!(
        bottom <= screen.bottom() / 2.0,
        "the banner runs to {bottom} in a {screen:?} window"
    );
}

/// The choropleth of the orders in `dir`, chosen as the Chart editor chooses one, beside a ranked
/// bar of the same column, live over the Protocol's tables.
fn live_map(dir: &Path) -> LiveDashboard {
    let choice = choose_choropleth(&runner(), Some(dir), "orders", &order_columns(), None)
        .expect("the choropleth is chosen");
    let spec = page(dir, &choice.block);
    LiveDashboard::load_str(&spec, Some(dir)).unwrap_or_else(|e| panic!("{e}\n{spec}"))
}

/// The map's plot on the page [`live_map`] builds, and the bar's.
const MAP: usize = 0;
const BAR: usize = 1;

/// The note under the map, as the window draws it over `live` on a frame of its own: its words,
/// and where it sits, beside the map's tile and the data area the map is drawn in.
fn drawn_note(live: LiveDashboard) -> (Option<String>, Option<[egui::Rect; 3]>) {
    let mut live = live;
    let composed = live.present().expect("the page composes");
    let mut boot = Boot::charts(composed);
    boot.live = Some(live);
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0));
    for _ in 0..2 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    }
    let doc = app.chart_doc();
    let notes = &doc.unmatched_notes;
    assert!(notes.len() <= 1, "one map, at most one note: {notes:?}");
    let Some(note) = notes.first() else {
        return (None, None);
    };
    assert_eq!(note.plot, MAP, "the note is the map's");
    let raster = doc
        .raster_rect
        .expect("a settled frame presented the raster");
    let plot = &doc.composed.plots[MAP];
    #[allow(clippy::cast_possible_truncation)]
    let placed = |r: brightfield_spec::layout::Rect| {
        egui::Rect::from_min_size(
            raster.min + egui::vec2(r.x as f32, r.y as f32),
            egui::vec2(r.width as f32, r.height as f32),
        )
    };
    (
        Some(note.text.clone()),
        Some([note.rect, placed(plot.rect), placed(plot.data_area())]),
    )
}

/// **The note under a choropleth counts the rows that matched no country and names the values
/// they hold**, most rows first: "EIRE" matches Ireland through the bundled aliases, so only
/// "Unspecified" and "European Community" are left, and the window writes them below the map.
#[test]
fn the_note_counts_and_names_unmatched_values() {
    let (_keep, dir) = orders_from(
        "note",
        &[
            "France",
            "EIRE",
            "EIRE",
            "EIRE",
            "Unspecified",
            "Unspecified",
            "European Community",
        ],
    );
    let mut live = live_map(&dir);
    let composed = live.present().expect("the page composes");
    let shapes = composed.plots[MAP]
        .shapes
        .as_ref()
        .expect("the map's shapes");
    assert_eq!(
        shapes.unmatched,
        Some(Unmatched {
            rows: 3,
            top: vec![
                ("Unspecified".to_string(), 2),
                ("European Community".to_string(), 1)
            ],
        })
    );
    let expected = "3 rows not drawn: Unspecified 2, European Community 1";
    assert_eq!(shapes.unmatched_note().as_deref(), Some(expected));

    let (text, placed) = drawn_note(live);
    assert_eq!(text.as_deref(), Some(expected), "the window writes it");
    let [note, tile, area] = placed.expect("placed");
    assert!(
        note.top() >= area.bottom() && note.bottom() <= tile.bottom() + 0.5,
        "below the map's data area, inside its tile: note {note:?}, area {area:?}, tile {tile:?}"
    );
    assert!(
        note.left() >= tile.left() && note.right() <= tile.right() + 0.5,
        "within the tile's width: note {note:?}, tile {tile:?}"
    );
}

/// **A table every row of which matched a country has no note.**
#[test]
fn no_note_when_every_row_matched() {
    let (_keep, dir) = orders_from("matched", &["France", "UK", "United Kingdom", "EIRE"]);
    let mut live = live_map(&dir);
    let composed = live.present().expect("the page composes");
    let shapes = composed.plots[MAP]
        .shapes
        .as_ref()
        .expect("the map's shapes");
    assert_eq!(
        shapes.unmatched,
        Some(Unmatched {
            rows: 0,
            top: Vec::new()
        })
    );
    assert_eq!(shapes.unmatched_note(), None);
    assert_eq!(drawn_note(live), (None, None), "the window writes none");
}

/// **The note counts the whole table, whatever the page has selected**: it says how much of the
/// table the join covers, so a country toggled on the bar, which narrows the map, leaves it as
/// it was.
#[test]
fn the_note_ignores_a_brush() {
    let (_keep, dir) = orders_from(
        "brush",
        &[
            "France",
            "EIRE",
            "EIRE",
            "EIRE",
            "Unspecified",
            "Unspecified",
            "European Community",
        ],
    );
    let mut live = live_map(&dir);
    let before = live.present().expect("the page composes");
    let note = before.plots[MAP]
        .shapes
        .as_ref()
        .and_then(|s| s.unmatched_note());
    assert!(note.is_some(), "a note before the toggle");
    let gesture = before.plots[BAR].gestures[0].clone();

    let after = live
        .apply(Interaction::Select {
            name: gesture.selection,
            contributor: gesture.contributor,
            predicate: SqlPredicate::Point {
                column: "\"country\"".to_string(),
                values: vec![ScalarValue::Text("France".to_string())],
                meta: None,
            },
        })
        .expect("the toggle re-composes");
    let shapes = after.plots[MAP].shapes.as_ref().expect("the map's shapes");
    let ireland = shapes
        .keys
        .iter()
        .position(|k| k.as_deref() == Some("IRL"))
        .expect("Ireland is drawn");
    assert_eq!(shapes.values[ireland], None, "the toggle narrowed the map");
    assert_eq!(shapes.unmatched_note(), note, "and left the note as it was");
}

/// **A keyed choropleth whose layer reads its table through a param (`from: $data`)**
/// resolves the key, clicks to select every spelling of the country, notes unmatched
/// rows, and follows `$data` when switched to another keyed table.
#[test]
fn a_choropleth_reading_its_table_through_a_param_selects_and_notes_unmatched_rows() {
    let (_keep, dir) = orders_from(
        "param-choropleth",
        &[
            "France",
            "UK",
            "United Kingdom",
            "Unspecified",
            "Unspecified",
            "European Community",
        ],
    );
    let choice = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
        .expect("orders choropleth is chosen");

    // Add a second keyed country table to verify switching `$data` live.
    record_sql(
        &runner(),
        &dir,
        "SELECT * FROM (VALUES (1, 'Spain', 8.0), (2, 'Atlantis', 2.0)) \
         AS v(id, country, amount)",
        "returns",
    )
    .expect("the returns step");
    choose_choropleth(&runner(), Some(&dir), "returns", &order_columns(), None)
        .expect("returns choropleth is chosen");

    let param_block = choice
        .block
        .replace(
            "params:\n  sel: { select: crossfilter }\n",
            "params:\n  sel: { select: crossfilter }\n  data: orders_countries\n",
        )
        .replace("from: 'orders_countries'", "from: $data");
    assert!(
        param_block.contains("data: orders_countries") && param_block.contains("from: $data"),
        "{param_block}"
    );

    let spec = page(&dir, &param_block);
    let mut live =
        LiveDashboard::load_str(&spec, Some(&dir)).unwrap_or_else(|e| panic!("{e}\n{spec}"));
    let composed = live.present().expect("the page composes");
    assert!(
        composed.diagnostics.diagnostics.is_empty(),
        "a keyed param choropleth earns no dead-toggle warning: {:?}",
        composed.diagnostics.diagnostics
    );

    let shapes = composed.plots[MAP]
        .shapes
        .as_ref()
        .expect("the map's shapes")
        .clone();
    assert_eq!(shapes.table.as_deref(), Some("orders_countries"));
    assert!(shapes.key.is_some(), "resolved through model geometry key");
    assert_eq!(
        shapes.unmatched_note().as_deref(),
        Some("3 rows not drawn: Unspecified 2, European Community 1")
    );

    let uk = shapes
        .keys
        .iter()
        .position(|k| k.as_deref() == Some("GBR"))
        .expect("United Kingdom is drawn");
    let clause = live
        .shape_clause(&shapes, uk)
        .expect("clicking a country selects it");
    assert_eq!(
        clause,
        SqlPredicate::Point {
            column: "\"country\"".to_string(),
            values: vec![
                ScalarValue::Text("UK".to_string()),
                ScalarValue::Text("United Kingdom".to_string()),
            ],
            meta: None,
        }
    );

    // Switching `$data` to the second keyed table updates table, unmatched note, and click clause.
    let switched = live
        .apply(Interaction::SetParam {
            name: "data".to_string(),
            value: brightfield_spec::ast::SpecValue::String("returns_countries".to_string()),
        })
        .expect("switching $data re-composes");
    let shapes_b = switched.plots[MAP]
        .shapes
        .as_ref()
        .expect("the map's shapes after switch")
        .clone();
    assert_eq!(shapes_b.table.as_deref(), Some("returns_countries"));
    assert_eq!(
        shapes_b.unmatched_note().as_deref(),
        Some("1 row not drawn: Atlantis 1")
    );
    let spain = shapes_b
        .keys
        .iter()
        .position(|k| k.as_deref() == Some("ESP"))
        .expect("Spain is drawn");
    assert_eq!(
        live.shape_clause(&shapes_b, spain),
        Some(SqlPredicate::Point {
            column: "\"country\"".to_string(),
            values: vec![ScalarValue::Text("Spain".to_string())],
            meta: None,
        })
    );
}

/// **A choropleth reading through `$data` whose join lost its relationship** names
/// the resolved table in its fault rather than `$data`.
#[test]
fn a_param_choropleth_whose_join_lost_its_relationship_names_the_table() {
    let (_keep, dir) = orders("param-lost-relationship");
    let choice = choose_choropleth(&runner(), Some(&dir), "orders", &order_columns(), None)
        .expect("the choropleth is chosen");
    let path = dir.join("model.ossie.yaml");
    let mut model = brightfield_ossie::read(&std::fs::read_to_string(&path).expect("a model"))
        .expect("the model reads");
    model.relationships.clear();
    std::fs::write(&path, brightfield_ossie::write(&model)).expect("the model writes");
    assert!(geometry_keys_in(&dir).is_empty(), "fixture check: no key");

    let param_block = choice
        .block
        .replace(
            "params:\n  sel: { select: crossfilter }\n",
            "params:\n  sel: { select: crossfilter }\n  data: orders_countries\n",
        )
        .replace("from: 'orders_countries'", "from: $data");
    assert!(
        param_block.contains("data: orders_countries") && param_block.contains("from: $data"),
        "{param_block}"
    );
    let spec = page(&dir, &param_block);
    let mut live =
        LiveDashboard::load_str(&spec, Some(&dir)).unwrap_or_else(|e| panic!("{e}\n{spec}"));
    let composed = live.present().expect("the countries behind still draw");
    let faults: Vec<&str> = composed
        .mark_faults
        .iter()
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(composed.mark_faults[0].own, "{:?}", composed.mark_faults);
    assert!(
        faults[0].contains("orders_countries")
            && faults[0].contains("records no relationship from orders_countries")
            && !faults[0].contains("$data"),
        "{faults:?}"
    );
}

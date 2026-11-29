//! **The choropleth kind**: offered for a table with a column of countries, and,
//! once chosen, written into the Protocol as the countries and a join step
//! before a plain-Mosaic world map is built over the join.
//!
//! The runner is the `brightfield-shell` binary cargo built for this suite,
//! which becomes `arc` under the runner variable. The bundled countries are
//! read from the Protocol's own folder, so a run needs no network.

use std::path::{Path, PathBuf};

use brightfield_engine::{ColumnProfile, SemanticType};
use brightfield_shell::boundaries::{
    add_countries, geometry_keys_in, undo, Added, CountryForm, COUNTRIES, COUNTRY_NAMES,
};
use brightfield_shell::chart_kinds::{self, choose_choropleth, choropleth_offer};
use brightfield_shell::operation::record_sql;
use brightfield_shell::run::{arc_with_args, Runner};
use brightfield_spec::{parse_spec, Format, ParseWarning};

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bf-choropleth-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A profiled column of `type_name`, with values and no label.
fn column(name: &str, type_name: &str) -> ColumnProfile {
    ColumnProfile {
        name: name.to_string(),
        type_name: type_name.to_string(),
        non_null: 6,
        nulls: 0,
        distinct: 4,
        min: None,
        max: None,
        semantic: SemanticType::NotAsked,
        moments: None,
    }
}

/// The profile of [`orders`]: an id, a column of countries by name, and an amount.
fn order_columns() -> Vec<ColumnProfile> {
    vec![
        column("id", "INTEGER"),
        column("country", "VARCHAR"),
        column("amount", "DOUBLE"),
    ]
}

/// A Protocol holding the step `orders`, recorded and not yet run: an id, a country by name, and
/// an amount on each row, one row's country (`Unspecified`) matching no country.
fn orders(name: &str) -> (TempDir, PathBuf) {
    let keep = TempDir::new(name);
    let out = arc_with_args(&runner(), &keep.0, &["init", "shop"]);
    assert!(out.succeeded, "arc init: {}", out.stderr);
    let dir = keep.0.join("shop");
    record_sql(
        &runner(),
        &dir,
        "SELECT * FROM (VALUES (1, 'France', 10.0), (2, 'UK', 5.0), (3, 'United Kingdom', 2.5), \
         (4, 'Spain', 1.0), (5, 'Unspecified', 4.0), (6, 'France', 3.0)) AS v(id, country, amount)",
        "orders",
    )
    .expect("the orders step");
    (keep, dir)
}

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

/// The rows of `sql` over the Protocol's database.
fn query(dir: &Path, sql: &str) -> Vec<serde_json::Value> {
    let out = arc_with_args(&runner(), dir, &["sql", "query", sql]);
    assert!(out.succeeded, "{sql}: {}", out.stderr);
    let answer: serde_json::Value = serde_json::from_str(&out.stdout).expect("arc answers JSON");
    answer["results"][0]["rows"]
        .as_array()
        .expect("rows")
        .clone()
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
        Some("A choropleth needs a Protocol of your own: open a data file or a folder.")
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

/// read from the table's values once it is made, since a profile carries no least or greatest value for text.
/// read from the table's values once it is made, since a profile holds none for text.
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
    // Two warnings are known, both on words that are Mosaic's: this build draws no `tip` on any
    // mark yet, and its geo layer does not take a `select: toggle` click yet. Any other warning
    // is the block's own.
    let warnings: Vec<&ParseWarning> = parsed
        .warnings
        .iter()
        .filter(|w| {
            !matches!(w, ParseWarning::UnconsumedMarkOption { mark, key } if mark == "geo" && key == "tip")
                && !matches!(w, ParseWarning::Unimplemented { name, .. } if name == "toggle")
        })
        .collect();
    assert!(warnings.is_empty(), "{warnings:?}\n{block}");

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
    assert_eq!(layers[1]["tip"], true);
    assert!(layers[1].get("geometry").is_none(), "the default geometry");
    assert_eq!(layers[2]["select"], "toggle");
    assert_eq!(layers[2]["as"], "$sel");
    let plot = &yaml["hconcat"][0];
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

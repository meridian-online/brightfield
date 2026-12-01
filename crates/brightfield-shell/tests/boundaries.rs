//! The bundled countries and copying them into a Protocol.
//!
//! The runner is the `brightfield-shell` binary cargo built for this suite,
//! which becomes `arc` under the runner variable. The bundled files are read
//! from the Protocol's own folder by a relative path, so a run needs no network.

use std::path::{Path, PathBuf};

use brightfield_shell::boundaries::{add_countries, Added, COUNTRIES, COUNTRY_NAMES};
use brightfield_shell::operation::record_sql;
use brightfield_shell::run::{arc_with_args, Runner};

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bf-boundaries-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An empty Protocol, as `arc init` makes it: a folder `map` in a directory of
/// the test's own, holding a manifest with no steps.
fn empty_protocol(name: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new(name);
    let out = arc_with_args(&runner(), dir.path(), &["init", "map"]);
    assert!(out.succeeded, "arc init: {}", out.stderr);
    let protocol = dir.path().join("map");
    (dir, protocol)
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

#[test]
fn add_countries_records_two_steps_that_read_offline() {
    let (_keep, dir) = empty_protocol("offline");
    assert_eq!(
        add_countries(&runner(), &dir).expect("the countries are added"),
        Added::Recorded
    );
    assert_eq!(step_names(&dir), [COUNTRIES, COUNTRY_NAMES]);
    for file in ["countries_110m.parquet", "country_names.parquet"] {
        assert!(dir.join("data/boundaries").join(file).is_file());
    }

    let run = arc_with_args(&runner(), &dir, &["run"]);
    assert!(run.succeeded, "the run: {}{}", run.stdout, run.stderr);

    // geom reaches the table as text, every outline parses, and none is empty.
    assert_eq!(
        query(
            &dir,
            "SELECT typeof(geom), count(*), \
                    count(*) FILTER (WHERE json_valid(geom) \
                       AND json_extract_string(geom, '$.type') IN ('Polygon', 'MultiPolygon')) \
             FROM countries GROUP BY 1"
        ),
        [serde_json::json!(["VARCHAR", 177, 177])]
    );
    // The names are folded as the brief says, so "Côte d'Ivoire" is found by its
    // folded spelling, and the aliases map to their countries.
    assert_eq!(
        query(
            &dir,
            "SELECT name_key, iso_a3 FROM country_names \
             WHERE name_key IN ('gbr', 'uk', 'eire', 'deutschland', \
                                strip_accents(lower(trim('Côte d''Ivoire')))) \
             ORDER BY name_key"
        ),
        [
            serde_json::json!(["cote d'ivoire", "CIV"]),
            serde_json::json!(["deutschland", "DEU"]),
            serde_json::json!(["eire", "IRL"]),
            serde_json::json!(["gbr", "GBR"]),
            serde_json::json!(["uk", "GBR"]),
        ]
    );
}

/// The rows of one SELECT against the Protocol's tables, as `arc sql query` prints them.
fn query(dir: &Path, sql: &str) -> Vec<serde_json::Value> {
    let out = arc_with_args(&runner(), dir, &["sql", "query", sql]);
    assert!(out.succeeded, "{sql}: {}", out.stderr);
    let answer: serde_json::Value = serde_json::from_str(&out.stdout).expect("arc prints JSON");
    answer["results"][0]["rows"]
        .as_array()
        .expect("the statement returned rows")
        .clone()
}

#[test]
fn a_step_of_the_analysts_own_named_countries_is_refused() {
    let (_keep, dir) = empty_protocol("clash");
    record_sql(&runner(), &dir, "SELECT 1 AS x", COUNTRIES).expect("an own step");
    let before = step_names(&dir);
    let e = add_countries(&runner(), &dir).unwrap_err();
    assert!(e.contains(COUNTRIES), "{e}");
    assert_eq!(step_names(&dir), before);
    assert!(!dir.join("data/boundaries").exists(), "nothing was written");
}

#[test]
fn add_countries_twice_records_once() {
    let (_keep, dir) = empty_protocol("twice");
    assert_eq!(add_countries(&runner(), &dir).unwrap(), Added::Recorded);
    let before = step_names(&dir);
    assert_eq!(add_countries(&runner(), &dir).unwrap(), Added::AlreadyThere);
    assert_eq!(step_names(&dir), before);
}

/// **The copy a map draws its countries from is made from the bundled step
/// alone, and made again only when it would differ.** A second open of an
/// unchanged Protocol leaves the file as it was; a step of the analyst's own
/// named `countries` gives no copy, whatever its columns.
#[test]
fn the_backdrop_copy_reads_the_bundled_step_and_is_not_rewritten_unchanged() {
    use brightfield_shell::boundaries::backdrop_copy;
    let (_keep, dir) = empty_protocol("copy");
    add_countries(&runner(), &dir).expect("the countries are added");
    let run = arc_with_args(&runner(), &dir, &["run"]);
    assert!(run.succeeded, "the run: {}{}", run.stdout, run.stderr);

    let copy = backdrop_copy(&dir).expect("the bundled step gives a copy");
    let written = std::fs::metadata(&copy).and_then(|m| m.modified()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_eq!(backdrop_copy(&dir).as_deref(), Some(copy.as_path()));
    assert_eq!(
        std::fs::metadata(&copy).and_then(|m| m.modified()).unwrap(),
        written,
        "an unchanged copy was written again"
    );

    // An own step of that name, with the same columns, is not the backdrop.
    let (_keep, own) = empty_protocol("own-countries");
    record_sql(
        &runner(),
        &own,
        "SELECT 'GBR' AS iso_a3, 'United Kingdom' AS name, '{}' AS geom",
        COUNTRIES,
    )
    .expect("an own step");
    let run = arc_with_args(&runner(), &own, &["run"]);
    assert!(run.succeeded, "the run: {}{}", run.stdout, run.stderr);
    assert_eq!(
        backdrop_copy(&own),
        None,
        "the analyst's own countries are not drawn"
    );
}

/// A Protocol holding a step `table` of `values`, one row each with an `id` in order and the
/// value in `column`, a `NULL` for `None`, run so the table is made.
fn protocol_of(
    name: &str,
    table: &str,
    column: &str,
    values: &[Option<&str>],
) -> (TempDir, PathBuf) {
    let (keep, dir) = empty_protocol(name);
    record_sql(&runner(), &dir, &values_sql(column, values), table).expect("the source table");
    run(&dir);
    (keep, dir)
}

/// A SELECT of `values` as rows of an `id`, from 1, and `column`.
fn values_sql(column: &str, values: &[Option<&str>]) -> String {
    let rows: Vec<String> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let value = v.map_or_else(
                || "NULL::VARCHAR".to_string(),
                |s| format!("'{}'", s.replace('\'', "''")),
            );
            format!("({}, {value})", i + 1)
        })
        .collect();
    format!(
        "SELECT * FROM (VALUES {}) AS v(id, \"{}\")",
        rows.join(", "),
        column.replace('"', "\"\"")
    )
}

/// Each row's `iso_a3` in the joined table `step`, in `id` order.
fn codes(dir: &Path, step: &str) -> Vec<serde_json::Value> {
    query(
        dir,
        &format!(
            "SELECT iso_a3 FROM \"{}\" ORDER BY id",
            step.replace('"', "\"\"")
        ),
    )
    .into_iter()
    .map(|row| row[0].clone())
    .collect()
}

fn run(dir: &Path) {
    let run = arc_with_args(&runner(), dir, &["run"]);
    assert!(run.succeeded, "the run: {}{}", run.stdout, run.stderr);
}

/// **A column of two-letter codes, of three-letter codes, or of names each finds its country**,
/// whatever the case of the code.
#[test]
fn codes_and_names_both_match() {
    use brightfield_shell::boundaries::{add_country_join, CountryForm};
    let (_keep, dir) = empty_protocol("forms");
    let cases = [
        ("alpha2", CountryForm::Alpha2, ["FR", "gb", "de"]),
        ("alpha3", CountryForm::Alpha3, ["FRA", "gbr", "Deu"]),
        (
            "names",
            CountryForm::Name,
            ["France", "united kingdom", "Deutschland"],
        ),
    ];
    for (table, _, values) in &cases {
        let values: Vec<Option<&str>> = values.iter().map(|v| Some(*v)).collect();
        record_sql(&runner(), &dir, &values_sql("country", &values), table).expect("a table");
    }
    run(&dir);
    for (table, form, _) in &cases {
        let join = add_country_join(&runner(), &dir, table, "country", *form).expect("the join");
        assert_eq!(join.step, format!("{table}_countries"));
        assert_eq!(join.key, "iso_a3");
    }
    run(&dir);
    for (table, _, _) in &cases {
        assert_eq!(
            codes(&dir, &format!("{table}_countries")),
            [
                serde_json::json!("FRA"),
                serde_json::json!("GBR"),
                serde_json::json!("DEU")
            ],
            "{table}"
        );
    }
}

/// **A null or blank country never matches; case and surrounding space never stop a match.**
#[test]
fn nulls_blanks_and_case_in_the_country_column() {
    use brightfield_shell::boundaries::{add_country_join, CountryForm};
    let (_keep, dir) = protocol_of(
        "blanks",
        "orders",
        "country",
        &[None, Some(""), Some(" france ")],
    );
    record_sql(
        &runner(),
        &dir,
        &values_sql("code", &[None, Some(""), Some(" fr ")]),
        "coded",
    )
    .expect("a table of codes");
    run(&dir);
    add_country_join(&runner(), &dir, "orders", "country", CountryForm::Name).expect("names");
    add_country_join(&runner(), &dir, "coded", "code", CountryForm::Alpha2).expect("codes");
    run(&dir);
    let want = [
        serde_json::Value::Null,
        serde_json::Value::Null,
        serde_json::json!("FRA"),
    ];
    assert_eq!(codes(&dir, "orders_countries"), want);
    assert_eq!(codes(&dir, "coded_countries"), want);
}

/// **Two spellings of one country fill one country**, with both spellings' rows.
#[test]
fn two_spellings_fill_one_country() {
    use brightfield_shell::boundaries::{add_country_join, CountryForm};
    let (_keep, dir) = protocol_of(
        "spellings",
        "orders",
        "country",
        &[Some("UK"), Some("United Kingdom")],
    );
    add_country_join(&runner(), &dir, "orders", "country", CountryForm::Name).expect("the join");
    run(&dir);
    assert_eq!(
        codes(&dir, "orders_countries"),
        [serde_json::json!("GBR"), serde_json::json!("GBR")]
    );
    assert_eq!(
        query(
            &dir,
            "SELECT iso_a3, count(*) FROM orders_countries GROUP BY iso_a3"
        ),
        [serde_json::json!(["GBR", 2])]
    );
}

/// **Quotes in the table's name, the column's name and the value keep the SQL valid**, and an
/// accent folds to the match.
#[test]
fn quoted_names_and_accented_values() {
    use brightfield_shell::boundaries::{add_country_join, CountryForm};
    let (_keep, dir) = protocol_of(
        "quotes",
        "o\"rders",
        "pays d'origine",
        &[Some("Cote d'Ivoire"), Some("Côte d'Ivoire")],
    );
    let step = add_country_join(
        &runner(),
        &dir,
        "o\"rders",
        "pays d'origine",
        CountryForm::Name,
    )
    .expect("the join")
    .step;
    assert_eq!(step, "o\"rders_countries");
    run(&dir);
    assert_eq!(
        codes(&dir, &step),
        [serde_json::json!("CIV"), serde_json::json!("CIV")]
    );
}

/// **The join keeps every row of the table**: none dropped for a value that matched nothing, and
/// none repeated for a value that matched.
#[test]
fn every_row_survives_the_join() {
    use brightfield_shell::boundaries::{add_country_join, CountryForm};
    let values = [
        Some("UK"),
        Some("UK"),
        Some("Atlantis"),
        None,
        Some(""),
        Some("France"),
        Some("gbr"),
    ];
    let (_keep, dir) = protocol_of("rows", "orders", "country", &values);
    add_country_join(&runner(), &dir, "orders", "country", CountryForm::Name).expect("the join");
    run(&dir);
    assert_eq!(
        query(
            &dir,
            "SELECT (SELECT count(*) FROM orders), (SELECT count(*) FROM orders_countries), \
                    (SELECT count(DISTINCT id) FROM orders_countries)"
        ),
        [serde_json::json!([7, 7, 7])]
    );
    // Every column of the table is kept, and the code the join adds comes after them. No row
    // holds a copy of its country's outline, which a map takes from the countries by the code.
    assert_eq!(
        query(
            &dir,
            "SELECT list(column_name) FROM (DESCRIBE SELECT * FROM orders_countries)"
        ),
        [serde_json::json!([["id", "country", "iso_a3"]])]
    );
    // The step is a table, so a query of it reads the codes as stored and does not match
    // every row again.
    assert_eq!(
        query(
            &dir,
            "SELECT table_type FROM information_schema.tables WHERE table_name = 'orders_countries'"
        ),
        [serde_json::json!(["BASE TABLE"])]
    );
}

/// **The join the engine's timing test runs is the statement a Protocol records**, byte for
/// byte, so the speed it holds is the speed of the step an analyst's map reads.
#[test]
fn the_timed_join_is_the_statement_a_protocol_records() {
    use brightfield_shell::boundaries::{add_country_join, country_join_statement, CountryForm};
    let statement = format!(
        "{}\n",
        country_join_statement("orders", "country", CountryForm::Name)
    );
    assert_eq!(
        statement,
        include_str!("../../brightfield-engine/tests/data/orders_countries.sql")
    );
    let (_keep, dir) = protocol_of("timed", "orders", "country", &[Some("UK")]);
    add_country_join(&runner(), &dir, "orders", "country", CountryForm::Name).expect("the join");
    let text = std::fs::read_to_string(dir.join("arcform.yaml")).expect("the manifest reads");
    let manifest = brightfield_protocol::parse_manifest_str(&text).expect("the manifest parses");
    let model = manifest
        .steps
        .iter()
        .find(|s| s.name == "orders_countries")
        .and_then(|s| s.sql.clone())
        .expect("the join step names its model file");
    assert_eq!(
        std::fs::read_to_string(dir.join(model)).expect("the model file reads"),
        statement
    );
}

/// **The join's relationship in the model reaches the lowering**: the key it names is read back
/// from the model file, and a geo layer over the joined table that counts its rows, emitted
/// through the live dashboard a Protocol's panel opens as, groups by the key and attaches the
/// shapes. Adding the join a second time records nothing more.
#[test]
fn the_relationship_reaches_the_lowerer() {
    use brightfield_shell::boundaries::{add_country_join, geometry_keys, CountryForm};
    use brightfield_sql::lower::GeometryKey;
    let (_keep, dir) = protocol_of("lowerer", "orders", "country", &[Some("UK")]);
    let join = add_country_join(&runner(), &dir, "orders", "country", CountryForm::Name)
        .expect("the join");
    let read_model = || {
        let text = std::fs::read_to_string(dir.join("model.ossie.yaml")).expect("a model file");
        brightfield_ossie::read(&text).expect("the model reads")
    };
    let model = read_model();
    let keys = geometry_keys(&model);
    assert_eq!(
        keys.into_iter().collect::<Vec<_>>(),
        [(
            "orders_countries".to_string(),
            GeometryKey {
                key: "iso_a3".to_string(),
                shapes: COUNTRIES.to_string(),
                shapes_key: "iso_a3".to_string(),
            }
        )]
    );
    let r = &model.relationships[0];
    assert_eq!(
        (r.from.as_str(), r.to.as_str()),
        ("orders_countries", COUNTRIES)
    );
    // The geometry the relationship names is the countries' own column.
    assert_eq!(r.meta.other["geometry"], "geom");
    assert_eq!(r.meta.other["source_column"], "country");

    let steps = step_names(&dir);
    assert_eq!(
        add_country_join(&runner(), &dir, "orders", "country", CountryForm::Name),
        Ok(join)
    );
    assert_eq!(step_names(&dir), steps, "the join step is reused");
    assert_eq!(read_model().relationships.len(), 1);

    let spec = "data:\n  orders_countries: [{ iso_a3: GBR }]\n  countries: [{ iso_a3: GBR, name: United Kingdom, geom: '{}' }]\nplot:\n  - mark: geo\n    data: { from: orders_countries }\n    fill: { count: }\n";
    let mut live =
        brightfield_shell::pipeline::LiveDashboard::load_str(spec, Some(&dir)).expect("loads");
    let _ = live.present();
    let sql = live.coordinator().session().executed_sql();
    assert!(
        sql.iter()
            .any(|s| s.contains("FROM \"countries\" AS s LEFT JOIN") && s.contains("GROUP BY 1")),
        "the layer groups by the key and attaches the shapes: {sql:#?}"
    );
}

/// **A table with columns of its own named `iso_a3` and `geom` keeps them**, and the join adds the
/// matched code under a free name, which the model and the lowering then use: the map groups by
/// the matched code, not by the analyst's raw one, and takes the outlines from the countries, not
/// from the analyst's `geom`.
#[test]
fn a_column_named_like_the_joins_own_keeps_its_name() {
    use brightfield_shell::boundaries::{add_country_join, geometry_keys, CountryForm};
    let (_keep, dir) = empty_protocol("clash-columns");
    record_sql(
        &runner(),
        &dir,
        "SELECT * FROM (VALUES (1, 'fra', 'mine'), (2, ' gbr ', 'mine')) AS v(id, iso_a3, geom)",
        "orders",
    )
    .expect("the source table");
    run(&dir);
    let join = add_country_join(&runner(), &dir, "orders", "iso_a3", CountryForm::Alpha3)
        .expect("the join");
    assert_eq!(
        (join.step.as_str(), join.key.as_str()),
        ("orders_countries", "iso_a3_matched")
    );
    run(&dir);
    assert_eq!(
        query(
            &dir,
            "SELECT iso_a3, iso_a3_matched, geom FROM orders_countries ORDER BY id"
        ),
        [
            serde_json::json!(["fra", "FRA", "mine"]),
            serde_json::json!([" gbr ", "GBR", "mine"]),
        ]
    );

    let text = std::fs::read_to_string(dir.join("model.ossie.yaml")).expect("a model file");
    let model = brightfield_ossie::read(&text).expect("the model reads");
    let keys = geometry_keys(&model);
    assert_eq!(keys["orders_countries"].key, "iso_a3_matched");
    assert_eq!(model.relationships[0].meta.other["geometry"], "geom");

    let spec = "data:\n  orders_countries: [{ iso_a3: fra, iso_a3_matched: FRA, geom: mine }]\n  countries: [{ iso_a3: FRA, name: France, geom: '{}' }]\nplot:\n  - mark: geo\n    data: { from: orders_countries }\n    fill: { count: }\n";
    let mut live =
        brightfield_shell::pipeline::LiveDashboard::load_str(spec, Some(&dir)).expect("loads");
    let _ = live.present();
    let sql = live.coordinator().session().executed_sql();
    assert!(
        sql.iter()
            .any(|s| s.contains("ON s.\"iso_a3\" = a.\"iso_a3_matched\"")),
        "the layer groups by the matched code: {sql:#?}"
    );
}

/// **A step of the analyst's own named `<table>_countries` is refused**, with nothing written.
#[test]
fn a_step_of_the_analysts_own_named_like_the_join_is_refused() {
    use brightfield_shell::boundaries::{add_country_join, CountryForm};
    let (_keep, dir) = protocol_of("own-join", "orders", "country", &[Some("UK")]);
    record_sql(&runner(), &dir, "SELECT 1 AS x", "orders_countries").expect("an own step");
    let before = step_names(&dir);
    let e = add_country_join(&runner(), &dir, "orders", "country", CountryForm::Name).unwrap_err();
    assert!(e.contains("orders_countries"), "{e}");
    assert_eq!(step_names(&dir), before);
    assert!(
        !dir.join("model.ossie.yaml").exists(),
        "no model was written"
    );
    assert!(
        !dir.join("data/boundaries").exists(),
        "no countries were copied"
    );
}

/// **A folder with no model file, or one that does not read, names no keys**, and says so rather
/// than failing.
#[test]
fn the_keys_of_a_missing_or_unreadable_model_are_none() {
    use brightfield_shell::boundaries::geometry_keys_in;
    let dir = TempDir::new("no-model");
    assert!(geometry_keys_in(dir.path()).is_empty());
    std::fs::write(
        dir.path().join("model.ossie.yaml"),
        "relationships: [ { name: \n",
    )
    .unwrap();
    assert!(geometry_keys_in(dir.path()).is_empty());
    std::fs::write(dir.path().join("model.ossie.yaml"), "just: text\n").unwrap();
    assert!(geometry_keys_in(dir.path()).is_empty());
}

/// **Every shipped start that carries the countries carries the app's own copy**, byte for byte,
/// as `scripts/fetch-boundaries.sh` writes them all, so a refreshed cut cannot leave a start on
/// the old one unnoticed.
#[test]
fn every_start_ships_the_bundled_countries_as_they_are() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/boundaries");
    let mut carried = 0;
    for start in brightfield_shell::starts::STARTS {
        let Some(protocol) = start.protocol.as_ref() else {
            continue;
        };
        for (path, bytes) in protocol.files {
            let Some(file) = path.strip_prefix("data/boundaries/") else {
                continue;
            };
            let bundled = std::fs::read(assets.join(file))
                .unwrap_or_else(|e| panic!("{}: {file} is not bundled: {e}", start.id));
            assert!(
                *bytes == bundled.as_slice(),
                "{}: {path} differs from the app's own copy",
                start.id
            );
            carried += 1;
        }
    }
    assert_eq!(carried, 4, "two starts carry the pair");
}

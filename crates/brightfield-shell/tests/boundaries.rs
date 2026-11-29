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

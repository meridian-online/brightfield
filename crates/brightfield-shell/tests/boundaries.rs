//! The bundled countries and copying them into a Protocol.
//!
//! The runner is the `brightfield-shell` binary cargo built for this suite,
//! which becomes `arc` under the runner variable. The bundled files are read
//! from the Protocol's own folder by a relative path, so a run needs no network.

use std::path::{Path, PathBuf};

use brightfield_shell::boundaries::{add_countries, Added, COUNTRIES, COUNTRY_NAMES};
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

    let conn = duckdb::Connection::open_in_memory().expect("an in-memory DuckDB");
    let file = dir.join("data/boundaries/countries_110m.parquet");
    let file = file.display();
    let rows: i64 = conn
        .query_row(
            &format!("SELECT count(*) FROM read_parquet('{file}')"),
            [],
            |r| r.get(0),
        )
        .expect("the rows count");
    assert_eq!(rows, 177);
    let unparsed: i64 = conn
        .query_row(
            &format!(
                "SELECT count(*) FROM read_parquet('{file}') \
                 WHERE NOT json_valid(geom) \
                    OR json_extract_string(geom, '$.type') NOT IN ('Polygon', 'MultiPolygon')"
            ),
            [],
            |r| r.get(0),
        )
        .expect("the geometries check");
    assert_eq!(unparsed, 0);
}

#[test]
fn add_countries_twice_records_once() {
    let (_keep, dir) = empty_protocol("twice");
    assert_eq!(add_countries(&runner(), &dir).unwrap(), Added::Recorded);
    let before = step_names(&dir);
    assert_eq!(add_countries(&runner(), &dir).unwrap(), Added::AlreadyThere);
    assert_eq!(step_names(&dir), before);
}

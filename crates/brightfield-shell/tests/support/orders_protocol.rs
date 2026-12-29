//! A Protocol of orders with a column of countries, as the choropleth's suites
//! choose a map over: an id, a country by name, and an amount on each row, with
//! two spellings of one country and one country that matches none.
//!
//! The runner is the `brightfield-shell` binary cargo built for the suite,
//! which becomes `arc` under the runner variable. The bundled countries are
//! read from the Protocol's own folder, so a run needs no network.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use brightfield_engine::{ColumnProfile, SemanticType};
use brightfield_shell::operation::record_sql;
use brightfield_shell::run::{arc_with_args, Runner};

pub fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

/// A directory of a test's own, removed when the test ends.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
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
pub fn column(name: &str, type_name: &str) -> ColumnProfile {
    ColumnProfile {
        name: name.to_string(),
        type_name: type_name.to_string(),
        non_null: 6,
        nulls: 0,
        distinct: 4,
        min: None,
        max: None,
        semantic: SemanticType::NotAsked,
        temporal: None,
        top: None,
        example: None,
        moments: None,
        distinct_approximate: false,
        top_values: Vec::new(),
        struct_path: Vec::new(),
        struct_fields: Vec::new(),
    }
}

/// The profile of [`orders`]: an id, a column of countries by name, and an amount.
pub fn order_columns() -> Vec<ColumnProfile> {
    vec![
        column("id", "INTEGER"),
        column("country", "VARCHAR"),
        column("amount", "DOUBLE"),
    ]
}

/// A Protocol holding the step `orders`, recorded and not yet run: an id, a country by name, and
/// an amount on each row, one row's country (`Unspecified`) matching no country.
pub fn orders(name: &str) -> (TempDir, PathBuf) {
    orders_from(
        name,
        &[
            "France",
            "UK",
            "United Kingdom",
            "Spain",
            "Unspecified",
            "France",
        ],
    )
}

/// A Protocol holding the step `orders`, recorded and not yet run, with one row for each of
/// `countries` in turn: its id counting from 1, the country, and an amount, the same amounts
/// [`orders`] gives its six rows and 1 on any row past them.
pub fn orders_from(name: &str, countries: &[&str]) -> (TempDir, PathBuf) {
    let keep = TempDir::new(name);
    let out = arc_with_args(&runner(), &keep.0, &["init", "shop"]);
    assert!(out.succeeded, "arc init: {}", out.stderr);
    let dir = keep.0.join("shop");
    let amounts = [10.0, 5.0, 2.5, 1.0, 4.0, 3.0];
    let rows: Vec<String> = countries
        .iter()
        .enumerate()
        .map(|(i, country)| {
            let amount = amounts.get(i).copied().unwrap_or(1.0);
            format!("({}, '{}', {amount:?})", i + 1, country.replace('\'', "''"))
        })
        .collect();
    record_sql(
        &runner(),
        &dir,
        &format!(
            "SELECT * FROM (VALUES {}) AS v(id, country, amount)",
            rows.join(", ")
        ),
        "orders",
    )
    .expect("the orders step");
    (keep, dir)
}

/// The rows of `sql` over the Protocol's database.
pub fn query(dir: &Path, sql: &str) -> Vec<serde_json::Value> {
    let out = arc_with_args(&runner(), dir, &["sql", "query", sql]);
    assert!(out.succeeded, "{sql}: {}", out.stderr);
    let answer: serde_json::Value = serde_json::from_str(&out.stdout).expect("arc answers JSON");
    answer["results"][0]["rows"]
        .as_array()
        .expect("rows")
        .clone()
}

/// A ranked bar of the orders by country, beside the map in its `hconcat`, which
/// filters by the map and toggles a country of its own into the same selection.
const BAR_PLOT: &str = "  - plot:
    - mark: barX
      data: { from: orders, filterBy: $sel }
      x: { count: }
      y: country
    - select: toggleY
      as: $sel
";

/// The page: each step of the Protocol in `dir` as a source of the spec, then
/// the choropleth's block with the bar after it. A step's own statement is its
/// source, with the bundled files it reads named from the Protocol's folder,
/// so the window reads the tables the Protocol made, as they were made.
pub fn page(dir: &Path, block: &str) -> String {
    let text = std::fs::read_to_string(dir.join("arcform.yaml")).expect("the manifest reads");
    let manifest = brightfield_protocol::parse_manifest_str(&text).expect("the manifest parses");
    let mut out = String::from("data:\n");
    for step in manifest.top_level_steps() {
        let file = step
            .sql
            .clone()
            .expect("every step of this Protocol is SQL");
        let sql = std::fs::read_to_string(dir.join(&file)).expect("the step's statement reads");
        let sql = match sql.find(" AS\n") {
            Some(at) if sql.starts_with("CREATE") => sql[at + 4..].to_string(),
            _ => sql,
        };
        let sql = sql.replace(
            "'data/boundaries/",
            &format!("'{}/data/boundaries/", dir.display()),
        );
        out.push_str(&format!(
            "  {}: {}\n",
            step.name,
            serde_json::to_string(sql.trim()).expect("a statement quotes")
        ));
    }
    out.push_str(block);
    out.push_str(BAR_PLOT);
    out
}

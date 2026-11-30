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
        moments: None,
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

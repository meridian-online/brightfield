//! A geo layer that aggregates, run against the DuckDB actually linked in.
//!
//! When a table takes its geometry from a table of shapes through a key, the
//! lowering groups the rows by the key and then attaches each shape, rather
//! than grouping every row by its own copy of the geometry text. The point of
//! that shape is speed, so the speed is held here: over a million rows joined
//! to the bundled countries by the very step a Protocol records, the keyed
//! query costs no more than three times a plain `GROUP BY` of the analyst's
//! own column over the same rows. The rest of the file checks that both
//! lowered forms return what a choropleth needs.
//!
//! The ratio, not an absolute time, is asserted, and both queries are timed in
//! alternation so a busy machine slows them alike. It runs in the gate's debug
//! build as well as a release one, rather than skipping itself outside
//! release. Both queries spend their time in DuckDB, and a debug build slows
//! the two alike, so the ratio keeps its margin there. Measured on an Apple M5
//! Max: in a release build the plain query took 3 to 6 ms and the keyed one 1.1
//! to 1.4 times that, and in a debug build both took 50 to 100 ms. Over the
//! join recorded as a view, which matched every row again on each query, the
//! keyed one took about eight times the plain one in a release build.

use std::time::{Duration, Instant};

use brightfield_spec::ast::{AggregateFunc, Mark, MarkData, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::{PlotScales, StackOffset};
use brightfield_spec::vocab::{ImplStatus, MarkKind};
use brightfield_sql::lower::{GeoLowerer, GeometryKey, LowerCtx, MarkLower};
use duckdb::Connection;
use indexmap::IndexMap;

/// A geo mark over `table` with `fill: { count: }` and, when given, a data
/// filter.
fn counted_geo(table: &str, filter: Option<&str>) -> Mark {
    let mut extras = IndexMap::new();
    if let Some(f) = filter {
        extras.insert("filter".to_string(), SpecValue::String(f.to_string()));
    }
    let mut options = IndexMap::new();
    options.insert(
        "fill".to_string(),
        ValueOrParamRef::Value(SpecValue::Aggregate {
            func: AggregateFunc::Count,
            column: None,
        }),
    );
    Mark {
        kind: MarkKind::Geo,
        status: ImplStatus::Implemented,
        data: Some(MarkData::From {
            source: table.to_string(),
            filter_by: None,
            extras,
        }),
        options,
    }
}

/// The SQL the geo lowerer writes for `mark`, with `keys` as the declared
/// geometry keys.
fn lowered(mark: &Mark, keys: &IndexMap<String, GeometryKey>) -> String {
    let data_sources = IndexMap::new();
    let params = IndexMap::new();
    let dates = std::collections::BTreeSet::new();
    let ctx = LowerCtx {
        data_sources: &data_sources,
        params: &params,
        plot_px: None,
        scales: PlotScales::default(),
        domains: brightfield_spec::layout::DomainReadings::default(),
        stack_offset: StackOffset::default(),
        axis_ends: Default::default(),
        facets: brightfield_spec::layout::MarkFacets::default(),
        geometry_keys: keys,
        dates: &dates,
        zoned: &dates,
    };
    let plan = GeoLowerer.lower(mark, &ctx).expect("lowers");
    brightfield_sql::render::render_query(&plan, &mut Vec::new())
}

fn one_key(
    table: &str,
    key: &str,
    shapes: &str,
    shapes_key: &str,
) -> IndexMap<String, GeometryKey> {
    let mut keys = IndexMap::new();
    keys.insert(
        table.to_string(),
        GeometryKey {
            key: key.to_string(),
            shapes: shapes.to_string(),
            shapes_key: shapes_key.to_string(),
        },
    );
    keys
}

/// Run `sql` to the end, fetching every column as the engine does, and return
/// how long it took.
fn timed(conn: &Connection, sql: &str) -> Duration {
    let start = Instant::now();
    let mut stmt = conn.prepare(sql).expect("prepare");
    let rows: usize = stmt
        .query_arrow([])
        .expect("query")
        .map(|b| b.num_rows())
        .sum();
    let took = start.elapsed();
    assert!(rows > 0, "the query returned no rows: {sql}");
    took
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

/// The statement a Protocol records to join a table `orders` to the countries by its column
/// `country`, of names, exactly as the step's model file holds it. The shell's
/// `the_timed_join_is_the_statement_a_protocol_records` holds this file equal to what
/// `country_join_statement` writes, so the timing below is of the step a Protocol runs.
const JOIN_STEP: &str = include_str!("data/orders_countries.sql");

/// The bundled countries and their names, as the Protocol's `countries` and `country_names`
/// steps read them.
fn bundled_countries(conn: &Connection) {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../brightfield-shell/assets/boundaries"
    );
    conn.execute_batch(&format!(
        "CREATE TABLE countries AS SELECT * REPLACE (geom::VARCHAR AS geom) \
             FROM read_parquet('{dir}/countries_110m.parquet');
         CREATE TABLE country_names AS SELECT * FROM read_parquet('{dir}/country_names.parquet');"
    ))
    .expect("the bundled countries read");
}

#[test]
fn geo_key_lowering_is_within_three_times_a_plain_group_by() {
    let conn = Connection::open_in_memory().expect("open");
    bundled_countries(&conn);
    // A million orders over ten spellings of countries, one of which matches none, joined by
    // the step a Protocol records.
    conn.execute_batch(&format!(
        "CREATE TABLE orders AS
         SELECT (['United Kingdom', 'France', 'Germany', 'EIRE', 'USA', 'Spain', 'Unspecified',
                  'Netherlands', 'Côte d''Ivoire', 'Belgium'])[1 + (i * 7919) % 10] AS country,
                (i * 2654435761) % 1000 AS v
         FROM range(1000000) t(i);
         {JOIN_STEP}"
    ))
    .expect("seed");
    let matched: i64 = conn
        .query_row(
            "SELECT count(*) FROM orders_countries WHERE iso_a3 IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .expect("matched rows");
    assert_eq!(matched, 900_000, "nine spellings in ten match a country");

    // A brush-like filter narrows the rows in both, as a page's selection would.
    let keyed = lowered(
        &counted_geo("orders_countries", Some("v < 500")),
        &one_key("orders_countries", "iso_a3", "countries", "iso_a3"),
    );
    let plain = "SELECT country, count(*) FROM orders WHERE v < 500 GROUP BY 1";

    // One run of each before timing, so neither pays for a cold cache.
    timed(&conn, &keyed);
    timed(&conn, plain);
    let mut keyed_runs = Vec::new();
    let mut plain_runs = Vec::new();
    for _ in 0..9 {
        plain_runs.push(timed(&conn, plain));
        keyed_runs.push(timed(&conn, &keyed));
    }
    let (k, p) = (median(keyed_runs), median(plain_runs));
    eprintln!("keyed median {k:?}, plain GROUP BY median {p:?}");
    assert!(
        k <= p * 3,
        "the keyed geo query took {k:?}, more than three times a plain GROUP BY's {p:?}"
    );
}

#[test]
fn a_keyed_geo_layer_draws_every_shape_and_quotes_its_names() {
    let conn = Connection::open_in_memory().expect("open");
    conn.execute_batch(
        "CREATE TABLE \"wo\"\"rld\" AS SELECT * FROM (VALUES
             ('FRA', 'France', 'f'), ('DEU', 'Germany', 'd'), ('ESP', 'Spain', 'e')
         ) v(\"co\"\"de\", name, geom);
         CREATE TABLE \"o\"\"rders\" AS SELECT * FROM (VALUES
             ('FRA', 1), ('FRA', 2), ('DEU', 3), ('XXX', 4), (NULL, 5)
         ) v(\"pays d'origine\", n);",
    )
    .expect("seed");
    let sql = lowered(
        &counted_geo("o\"rders", None),
        &one_key("o\"rders", "pays d'origine", "wo\"rld", "co\"de"),
    );
    let mut stmt = conn.prepare(&sql).expect("prepare");
    let rows: Vec<(String, String, String, Option<f64>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    // Every shape, in key order; Spain has no rows and a null fill; the rows
    // whose key matches no shape are not drawn.
    assert_eq!(
        rows,
        vec![
            ("d".into(), "DEU".into(), "Germany".into(), Some(1.0)),
            ("e".into(), "ESP".into(), "Spain".into(), None),
            ("f".into(), "FRA".into(), "France".into(), Some(2.0)),
        ]
    );
}

#[test]
fn the_portable_form_leaves_out_rows_with_no_shape() {
    let conn = Connection::open_in_memory().expect("open");
    conn.execute_batch(
        "CREATE TABLE joined AS SELECT * FROM (VALUES
             ('a', 1), ('a', 2), ('b', 3), (NULL, 4), (NULL, 5)
         ) v(geom, n);",
    )
    .expect("seed");
    let sql = lowered(&counted_geo("joined", None), &IndexMap::new());
    let mut stmt = conn.prepare(&sql).expect("prepare");
    let rows: Vec<(String, f64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(rows, vec![("a".into(), 2.0), ("b".into(), 1.0)]);
}

#[test]
fn a_filter_on_the_key_leaves_antarctica_out_of_the_shapes() {
    // The choropleth's data layer carries the backdrop's `iso_a3 <> 'ATA'`, so
    // its batch holds the shapes the backdrop draws and no Antarctica, even
    // though Antarctica has no rows and would otherwise come back with a null
    // fill.
    let conn = Connection::open_in_memory().expect("open");
    conn.execute_batch(
        "CREATE TABLE countries AS SELECT * FROM (VALUES
             ('ATA', 'Antarctica', 'a'), ('FRA', 'France', 'f'), ('ESP', 'Spain', 'e')
         ) v(iso_a3, name, geom);
         CREATE TABLE orders_countries AS SELECT * FROM (VALUES
             ('France', 'FRA'), ('France', 'FRA'), ('Unspecified', NULL)
         ) v(country, iso_a3);",
    )
    .expect("seed");
    let sql = lowered(
        &counted_geo("orders_countries", Some("iso_a3 <> 'ATA'")),
        &one_key("orders_countries", "iso_a3", "countries", "iso_a3"),
    );
    let mut stmt = conn.prepare(&sql).expect("prepare");
    let rows: Vec<(String, Option<f64>)> = stmt
        .query_map([], |r| Ok((r.get(1)?, r.get(3)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(
        rows,
        vec![("ESP".into(), None), ("FRA".into(), Some(2.0))],
        "{sql}"
    );
}

//! Each transform of Mosaic's published spec against the SQL Mosaic writes.
//!
//! `data/mosaic_transforms.json` holds marks and the SQL Mosaic's own packages
//! gave for each (`data/make_mosaic_transforms.mjs` says how to write it
//! again). Both queries run over one table here, and the rows have to agree.
//! An assertion on SQL text could not tell a right answer written another way
//! from a wrong one.

use brightfield_engine::Engine;
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::ast::{AggregateFunc, Mark, SpecValue, ValueOrParamRef};
use brightfield_spec::transform::{bin_high_column, channel_output, draws_bin_span, TransformName};
use brightfield_spec::{parse_spec, Format};
use brightfield_sql::binding::ParamValues;
use brightfield_sql::bins::binned_operands;
use brightfield_sql::emit::{collect_marks, emit_query_keyed};
use brightfield_sql::lower::SourceFacts;
use duckdb::Connection;
use serde_json::Value;

/// The cases that need an extension DuckDB fetches, and which. They run in
/// tests of their own ([`check_with`]), and one listed here
/// that needs none fails [`every_transform_gives_mosaics_rows`].
const NEEDS_AN_EXTENSION: &[(&str, &str)] = &[
    ("centroid", "spatial"),
    ("centroidX", "spatial"),
    ("geojson", "spatial"),
    ("hll", "datasketches"),
    ("hll merged", "datasketches"),
    ("cpc", "datasketches"),
    ("cpc merged", "datasketches"),
    ("kll", "datasketches"),
];

/// Forty rows over seven months: a tie in no `d`, a null in `h` and in `v`, and
/// a column whose name needs quoting.
const TABLE: &str = "CREATE TABLE t AS SELECT \
    DATE '2024-01-15' + CAST(i * 5 AS INTEGER) AS d, \
    TIMESTAMP '2024-01-15 09:30:00' + INTERVAL (i * 31) HOUR AS at, \
    ['a', 'b', 'c'][1 + i % 3] AS g, \
    CASE WHEN i % 7 = 0 THEN NULL ELSE ['Up', 'down'][1 + i % 2] END AS h, \
    CASE WHEN i % 11 = 5 THEN NULL ELSE 1.5 + (i * 37) % 41 END::DOUBLE AS v, \
    (3 + (i * 17) % 43)::DOUBLE AS w, \
    CAST(i AS INTEGER) AS i, \
    {'name': 'n' || (i % 4)} AS s, \
    i * 2 AS \"odd name\" \
    FROM range(40) AS r(i)";

fn cases() -> Vec<Value> {
    serde_json::from_str(include_str!("data/mosaic_transforms.json")).expect("the fixture reads")
}

fn name(case: &Value) -> &str {
    case["name"].as_str().expect("a case has a name")
}

fn spec_value(value: &Value) -> SpecValue {
    match value {
        Value::String(text) => SpecValue::String(text.clone()),
        Value::Number(n) => match n.as_i64() {
            Some(n) => SpecValue::Integer(n),
            None => SpecValue::Float(n.as_f64().expect("a number")),
        },
        Value::Array(items) => SpecValue::Array(items.iter().map(spec_value).collect()),
        other => panic!("no param holds {other}"),
    }
}

/// Each column Mosaic returns `channel` in, with Brightfield's. A bar over a
/// bin has two: its edges.
fn outputs(mark: &Mark, channel: &str) -> Result<Vec<(String, String)>, String> {
    let bins = match mark.options.get(channel) {
        Some(ValueOrParamRef::Value(SpecValue::Bin { .. })) => true,
        Some(ValueOrParamRef::Value(SpecValue::Transform(t))) => t.as_bin().is_some(),
        _ => false,
    };
    let ours = output(mark, channel)?;
    Ok(if bins && draws_bin_span(mark.kind, channel) {
        vec![
            (format!("{channel}1"), ours),
            (format!("{channel}2"), bin_high_column(channel)),
        ]
    } else {
        vec![(channel.to_string(), ours)]
    })
}

/// The column Brightfield returns `channel` in.
fn output(mark: &Mark, channel: &str) -> Result<String, String> {
    Ok(match mark.options.get(channel) {
        Some(ValueOrParamRef::Value(SpecValue::Bin { operand, .. })) => operand.name().to_string(),
        Some(ValueOrParamRef::Value(SpecValue::Aggregate { func, column })) => match func {
            AggregateFunc::Count => "__bf_count".to_string(),
            _ => column.clone().expect("a column to summarise"),
        },
        _ => {
            channel_output(mark, channel)
                .ok_or_else(|| format!("`{channel}` has no column"))?
                .column
        }
    })
}

/// `sql`'s `columns` in one form: numbers as rounded doubles, all else as text.
fn comparable(conn: &Connection, sql: &str, columns: &[String]) -> Result<String, String> {
    let mut parts = Vec::new();
    for (at, column) in columns.iter().enumerate() {
        let column = format!("\"{}\"", column.replace('"', "\"\""));
        let kind: String = conn
            .query_row(
                &format!("SELECT any_value(typeof({column})) FROM ({sql})"),
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("{e}\n  in {sql}"))?;
        let number = ["INT", "DOUBLE", "FLOAT", "DECIMAL"]
            .iter()
            .any(|n| kind.contains(n) && !kind.contains('('))
            || kind.starts_with("DECIMAL");
        parts.push(if number {
            format!("('n' || round({column}::DOUBLE, 6)) AS c{at}")
        } else {
            format!("('t' || {column}::VARCHAR) AS c{at}")
        });
    }
    Ok(format!("SELECT {} FROM ({sql})", parts.join(", ")))
}

/// Run a case both ways. `Err` says how the rows differ.
fn check(conn: &Connection, case: &Value) -> Result<(), String> {
    let mut plot = serde_json::json!({ "mark": case["mark"], "data": { "from": "t" } });
    for (channel, value) in case["options"].as_object().expect("options") {
        plot[channel] = value.clone();
    }
    let mut spec = serde_json::json!({ "data": { "t": { "file": "t.parquet" } }, "plot": [plot] });
    let mut params = ParamValues::new();
    if let Some(written) = case["params"].as_object() {
        spec["params"] = case["params"].clone();
        for (param, value) in written {
            params.insert(param.clone(), spec_value(value));
        }
    }
    let parsed = parse_spec(&spec.to_string(), Format::Json).map_err(|e| e.to_string())?;
    let marks = collect_marks(&parsed.spec);
    let mut columns = Vec::new();
    for channel in case["options"].as_object().expect("options").keys() {
        columns.extend(outputs(marks[0], channel)?);
    }
    let (channels, ours): (Vec<String>, Vec<String>) = columns.into_iter().unzip();
    let query = emit_query_keyed(
        &parsed.spec,
        0,
        Some(&params),
        None,
        &[],
        None,
        &SourceFacts {
            dates: binned_operands(&parsed.spec, &SourceFacts::default())
                .into_iter()
                .filter(|(_, value)| value != "\"v\"")
                .collect(),
            ..SourceFacts::default()
        },
    )
    .map_err(|e| e.to_string())?;
    let reference = case["sql"].as_str().ok_or("Mosaic wrote no SQL")?;
    let found = comparable(conn, &query.sql, &ours)?;
    let expected = comparable(conn, reference, &channels)?;
    let count = |sql: &str| -> Result<i64, String> {
        conn.query_row(&format!("SELECT count(*) FROM ({sql})"), [], |r| r.get(0))
            .map_err(|e| format!("{e}\n  in {sql}"))
    };
    let missing = count(&format!("({expected}) EXCEPT ALL ({found})"))?;
    let extra = count(&format!("({found}) EXCEPT ALL ({expected})"))?;
    if count(&expected)? == 0 {
        return Err("Mosaic's SQL returned no rows, so nothing was compared".to_string());
    }
    if missing + extra > 0 {
        return Err(format!(
            "{missing} rows missing and {extra} extra\n  ours: {}\n  Mosaic's: {reference}",
            query.sql
        ));
    }
    Ok(())
}

#[test]
fn every_transform_gives_mosaics_rows() {
    let conn = Connection::open_in_memory().expect("duckdb opens");
    // `first` and `last` read rows in the order the table holds them.
    conn.execute_batch(&format!("SET threads = 1; {TABLE}"))
        .expect("the table is made");
    let mut wrong = Vec::new();
    for case in &cases() {
        let needs = NEEDS_AN_EXTENSION
            .iter()
            .find(|(listed, _)| *listed == name(case));
        match (check(&conn, case), needs) {
            (Err(why), None) => wrong.push(format!("{}: {why}", name(case))),
            (Ok(()), Some((listed, extension))) => {
                wrong.push(format!("{listed} passes without {extension}"));
            }
            _ => {}
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

/// Run the cases that need `extension` over the table with `setup` run on it.
fn check_with(extension: &str, setup: &str) {
    let conn = Connection::open_in_memory().expect("duckdb opens");
    conn.execute_batch(&format!("SET threads = 1; {TABLE}; {setup}"))
        .unwrap_or_else(|e| panic!("{extension} loads and the table is made: {e}"));
    let cases = cases();
    let mut wrong = Vec::new();
    for (listed, _) in NEEDS_AN_EXTENSION.iter().filter(|(_, e)| *e == extension) {
        let case = cases
            .iter()
            .find(|case| name(case) == *listed)
            .expect("a listed case is in the fixture");
        if let Err(why) = check(&conn, case) {
            wrong.push(format!("{listed}: {why}"));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
#[ignore = "network: installs DuckDB's spatial extension"]
fn centroids_and_outlines_give_mosaics_rows() {
    check_with(
        "spatial",
        "INSTALL spatial; LOAD spatial; \
         ALTER TABLE t ADD COLUMN geom GEOMETRY; \
         UPDATE t SET geom = ST_MakeEnvelope(i, 0, i + 2, i + 4)",
    );
}

#[test]
#[ignore = "network: installs the datasketches extension from its publisher's repository"]
fn sketches_give_mosaics_rows() {
    // Loading a chart that uses a sketch is what installs the extension.
    let spec = parse_spec(
        "data:\n  t:\n    - { v: 1 }\n    - { v: 2 }\nplot:\n  - mark: dot\n    data: { from: t }\n    \
         x: { count: }\n    y: { hllEstimate: { hllSketch: v } }\n",
        Format::Yaml,
    )
    .expect("the chart parses")
    .spec;
    let analysis = analyse_spec(&spec).expect("the chart is analysed");
    let mut session = Engine::new()
        .load_spec(spec, analysis, None)
        .expect("the chart loads")
        .session;
    session.execute_mark(0).expect("the sketch draws");
    check_with(
        "datasketches",
        "LOAD datasketches FROM query_farm; \
         ALTER TABLE t ADD COLUMN hll BLOB; \
         ALTER TABLE t ADD COLUMN cpc BLOB; \
         UPDATE t SET hll = s.hll, cpc = s.cpc FROM \
           (SELECT i AS row, datasketch_hll(12, i)::BLOB AS hll, \
                   datasketch_cpc(11, i)::BLOB AS cpc FROM t GROUP BY i) AS s \
           WHERE t.i = s.row",
    );
}

/// Mosaic was told these extents when it wrote each bin's SQL.
#[test]
fn the_fixture_was_written_for_this_tables_extents() {
    let conn = Connection::open_in_memory().expect("duckdb opens");
    conn.execute_batch(TABLE).expect("the table is made");
    let extents: String = conn
        .query_row(
            "SELECT concat_ws(' ', min(v), max(v), min(d), max(d), min(\"at\"), max(\"at\")) FROM t",
            [],
            |row| row.get(0),
        )
        .expect("the extents are read");
    assert_eq!(
        extents,
        "1.5 41.5 2024-01-15 2024-07-28 2024-01-15 09:30:00 2024-03-05 18:30:00"
    );
}

/// A transform added to the list has to be given a case.
#[test]
fn every_transform_has_a_case() {
    let cases = cases();
    let written: Vec<String> = cases.iter().map(|c| c["options"].to_string()).collect();
    for transform in TransformName::ALL {
        let key = format!("\"{}\":", transform.wire_name());
        assert!(
            written.iter().any(|options| options.contains(&key)),
            "{}",
            transform.wire_name()
        );
    }
    for (listed, _) in NEEDS_AN_EXTENSION {
        assert!(cases.iter().any(|c| name(c) == *listed), "{listed}");
    }
}

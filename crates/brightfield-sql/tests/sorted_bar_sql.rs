//! Gate: a lifted `sort:` becomes an `ORDER BY` on the VALUE and a `LIMIT`.
//!
//! Asserted through `emit_query`, the entry point the engine calls, rather
//! than on the plan a lowerer returned: a `QueryPlan::Limit` in the right
//! shape proves nothing about the bytes DuckDB is handed, and the selection
//! threading that runs between the two is exactly where the placement of a
//! `LIMIT` goes wrong.
//!
//! What the arithmetic of that ordering does to real rows is
//! `brightfield-engine`'s `sort_limit_oracle`; what it does to pixels is
//! `brightfield-shell`'s `sorted_bar_ink`. This file is about the SQL.

use brightfield_spec::{parse_spec, Format};
use brightfield_sql::emit::{emit_query, emit_query_sampled};
use brightfield_sql::ir::{Predicate, SampleRate};

/// The vendored upstream spec this idiom exists for, so what is asserted is
/// portability truth rather than a fixture written to match the code.
const SORTED_BARS: &str =
    include_str!("../../brightfield-spec/vendor/mosaic-specs/yaml/sorted-bars.yaml");

/// `emit_query` for one mark of a YAML source, with no selection.
fn sql(source: &str, mark: usize) -> String {
    let spec = parse_spec(source, Format::Yaml).expect("spec parses").spec;
    emit_query(&spec, mark, None, None).expect("mark emits").sql
}

/// `sorted-bars.yaml`: `sum(gold)` per nationality, ranked, ten bars.
#[test]
fn the_vendored_spec_orders_by_the_aggregate_alias_and_limits() {
    let emitted = sql(SORTED_BARS, 0);
    assert_eq!(
        emitted,
        "SELECT * FROM (SELECT * FROM (SELECT \"nationality\", \
         CAST(sum(\"gold\") AS DOUBLE) AS \"gold\" FROM (SELECT * FROM \
         (SELECT * FROM \"athletes\") AS _f WHERE \"nationality\" IS NOT NULL) \
         AS _a GROUP BY 1) AS _o ORDER BY \"gold\" DESC, \"nationality\" ASC) \
         AS _l LIMIT 10",
        "the order reads the aggregate's OUTPUT alias, the band is the \
         tiebreak, and the LIMIT is outside the ORDER BY"
    );
}

/// The order is on the aggregate, not on the band, and the direction is the
/// one the `-` asked for. Written as a separate spec so the assertion is about
/// the mechanism rather than about one vendored file's columns.
#[test]
fn ascending_and_descending_are_different_queries() {
    let base = "data:\n  t: [{ region: a, v: 1 }]\nplot:\n- mark: barX\n  \
                data: { from: t }\n  x: { sum: v }\n  y: region\n";
    let desc = sql(&format!("{base}  sort: {{ y: -x }}\n"), 0);
    let asc = sql(&format!("{base}  sort: {{ y: x }}\n"), 0);
    assert!(
        desc.contains("ORDER BY \"v\" DESC, \"region\" ASC"),
        "descending: {desc}"
    );
    assert!(
        asc.contains("ORDER BY \"v\" ASC, \"region\" ASC"),
        "ascending: {asc}"
    );
    assert!(
        !desc.contains("LIMIT") && !asc.contains("LIMIT"),
        "neither wrote a `limit:`, so neither may emit one"
    );
}

/// A `{count:}` bar orders by the reserved alias, because that is the column
/// the aggregate writes. Restating the alias rule at the `ORDER BY` instead of
/// reading it off the aggregate is how the two drift apart.
#[test]
fn a_counting_bar_orders_by_the_reserved_count_column() {
    let emitted = sql(
        "data:\n  t: [{ region: a }]\nplot:\n- mark: barX\n  data: { from: t }\n  \
         x: { count: }\n  y: region\n  sort: { y: -x, limit: 3 }\n",
        0,
    );
    assert!(
        emitted.contains("ORDER BY __bf_count DESC, \"region\" ASC"),
        "{emitted}"
    );
    assert!(emitted.ends_with("LIMIT 3"), "{emitted}");
}

/// A bar with a plain column on its value axis ranks its categories by the
/// total of that column and returns their rows, not the totals.
#[test]
fn a_bar_over_a_plain_column_ranks_its_categories_by_their_totals() {
    let emitted = sql(
        "data:\n  t: [{ region: a, v: 1 }]\nplot:\n- mark: barX\n  data: { from: t }\n  \
         x: v\n  y: region\n  sort: { y: -x, limit: 2 }\n",
        0,
    );
    assert_eq!(
        emitted,
        "WITH __bf_band_rows AS (SELECT *, row_number() OVER () AS __bf_band_row \
         FROM (SELECT * FROM \"t\") AS _i WHERE \"region\" IS NOT NULL), \
         __bf_bands AS (SELECT \"region\" AS __bf_band, row_number() OVER (ORDER BY \
         SUM(TRY_CAST(\"v\" AS DOUBLE)) FILTER (WHERE isfinite(TRY_CAST(\"v\" AS DOUBLE))) \
         DESC NULLS LAST, \"region\" ASC) AS __bf_band_rank \
         FROM __bf_band_rows GROUP BY \"region\") \
         SELECT r.* EXCLUDE (__bf_band_row) FROM __bf_band_rows AS r \
         JOIN __bf_bands AS b ON r.\"region\" = b.__bf_band WHERE b.__bf_band_rank <= 2 \
         ORDER BY b.__bf_band_rank, r.__bf_band_row",
        "the limit is on a category's rank, never on the rows"
    );
}

/// **The placement claim.** A brush must scope the rows the totals are built
/// from, and then the top n is taken of THAT — not the top n of everything,
/// filtered afterwards.
///
/// Read off `observable-latency.yaml`, whose ranked `barX` subscribes to a
/// selection its `params:` block DECLARES — `sorted-bars.yaml`'s `$query` is
/// created by an `as:` binding only, which no `filterBy` threads today
/// (`emit::plan_for_mark` calls that out as a pre-existing limitation), so it
/// cannot show this. The two placements are distinguishable in the text: the
/// predicate must land before the `GROUP BY`, which is inside both the
/// `ORDER BY` and the `LIMIT`.
#[test]
fn a_selection_reaches_past_the_limit_to_the_rows_being_aggregated() {
    let spec = parse_spec(
        include_str!("../../brightfield-spec/vendor/mosaic-specs/yaml/observable-latency.yaml"),
        Format::Yaml,
    )
    .expect("spec parses")
    .spec;
    let selections = vec![(
        "filter".to_string(),
        vec![(
            // The raster's plot, not the bar's own — a crossfilter selection
            // self-excludes, and a contributor from the same plot would
            // compile away and leave nothing to place.
            "root/vconcat[0]/plot[0]".to_string(),
            Predicate::Expr("\"time\" > 0".to_string()),
        )],
    )];
    let emitted = emit_query(&spec, 2, None, Some(&selections))
        .expect("mark emits")
        .sql;
    let predicate = emitted
        .find("\"time\" > 0")
        .expect("the selection predicate is in the query");
    let group_by = emitted.find("GROUP BY").expect("the bar aggregates");
    let limit = emitted.rfind("LIMIT").expect("the limit survives");
    assert!(
        predicate < group_by,
        "the selection must scope the rows the totals are built from: {emitted}"
    );
    assert!(
        group_by < limit,
        "and the limit must still be the outermost operator: {emitted}"
    );
}

/// A bar over a plain column is a row-level mark, so a session may sample it.
/// The selection still narrows the rows the categories are ranked by, and the
/// sample is taken of the rows the ranking keeps.
#[test]
fn a_selection_reaches_the_ranking_beneath_a_sample() {
    let spec = parse_spec(
        "params:\n  brush: { select: intersect }\ndata:\n  t: [{ region: a, v: 1, g: 1 }]\n\
         plot:\n- mark: barX\n  data: { from: t, filterBy: $brush }\n  x: v\n  y: region\n  \
         sort: { y: -x, limit: 2 }\n",
        Format::Yaml,
    )
    .expect("spec parses")
    .spec;
    let brush = vec![(
        "brush".to_string(),
        vec![(
            "root/elsewhere".to_string(),
            Predicate::Expr("\"g\" = 1".to_string()),
        )],
    )];
    let rate = SampleRate::from_exponent(4);
    assert!(rate.is_some(), "the session has a rate");
    let emitted = emit_query_sampled(&spec, 0, None, Some(&brush), &[], rate)
        .expect("mark emits")
        .sql;
    let predicate = emitted.find("\"g\" = 1").expect("the selection is there");
    let ranking = emitted.find("__bf_bands AS").expect("the ranking is there");
    let sample = emitted.find("hash(_s)").expect("the sample is there");
    assert!(
        predicate < ranking && ranking < sample,
        "the selection, then the ranking, then the sample: {emitted}"
    );
}

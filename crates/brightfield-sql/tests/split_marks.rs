//! **A mark split into small multiples by `fx` / `fy` is grouped by the
//! columns it is split by**, so each panel has bars, cells and stacks of its
//! own, and a mark that is not split asks the database what it always asked.

use brightfield_spec::parse::{parse_spec, Format};
use brightfield_sql::emit::{emit_query, emit_query_sampled};
use brightfield_sql::ir::{Predicate, SampleRate};

/// `mark` as the one layer of a plot, emitted on one line.
fn sql(mark: &str, plot: &str) -> String {
    let yaml = format!("plot:\n- {{ data: {{ from: t }}, {mark} }}\n{plot}");
    let spec = parse_spec(&yaml, Format::Yaml).expect("parses").spec;
    emit_query(&spec, 0, None, None)
        .expect("emits")
        .sql
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn a_split_bar_and_cell_group_by_the_columns_they_are_split_by() {
    let bar = sql(
        "mark: barY, x: site, y: { sum: load }, fx: year, fy: region",
        "",
    );
    assert!(
        bar.contains("SELECT \"site\", \"year\", \"region\", CAST(sum"),
        "{bar}"
    );
    assert!(bar.contains("GROUP BY 1, 2, 3)"), "{bar}");
    let cell = sql(
        "mark: cell, x: day, y: hour, fill: { count: }, fy: region",
        "",
    );
    assert!(
        cell.contains("SELECT \"day\", \"hour\", \"region\", "),
        "{cell}"
    );
    assert!(cell.contains("GROUP BY 1, 2, 3)"), "{cell}");
}

/// A dot, a line and an area draw a figure a group in each panel, as a bar does.
#[test]
fn a_split_summary_is_worked_out_for_each_panel() {
    for mark in ["dot", "line", "areaY"] {
        let plain = format!("mark: {mark}, x: site, y: {{ avg: load }}");
        let whole = sql(&plain, "");
        assert!(whole.contains("GROUP BY 1)"), "{whole}");
        let split = sql(&format!("{plain}, fx: year"), "");
        assert!(split.contains("SELECT \"site\", \"year\", "), "{split}");
        assert!(split.contains("GROUP BY 1, 2)"), "{split}");
    }
}

/// The unsplit statement is the split one's control: naming a column the mark
/// may not be split by leaves the query as it was.
#[test]
fn a_mark_kept_out_of_the_split_emits_what_it_did() {
    let plain = "mark: barY, x: site, y: { sum: load }";
    let whole = sql(plain, "");
    assert_eq!(sql(&format!("{plain}, fx: year, facet: null"), ""), whole);
    assert_eq!(
        sql(&format!("{plain}, fx: year"), "projectionType: mercator\n"),
        whole
    );
    assert_ne!(sql(&format!("{plain}, fx: year"), ""), whole);
}

/// The same of a histogram, whose `fx` would otherwise divide its stack.
#[test]
fn a_histogram_kept_out_of_the_split_is_stacked_whole() {
    for fx in ["year", "{ sql: 'year % 2' }"] {
        let plain = "mark: rectY, x: { bin: a }, y: { count: }, stroke: kind";
        assert_eq!(
            sql(&format!("{plain}, fx: {fx}, facet: null"), ""),
            sql(plain, "")
        );
        assert_ne!(sql(&format!("{plain}, fx: {fx}"), ""), sql(plain, ""));
    }
}

#[test]
fn a_bar_split_by_its_own_category_is_grouped_by_it_once() {
    let bar = sql("mark: barY, x: site, y: { sum: load }, fx: site", "");
    assert!(bar.contains("SELECT \"site\", CAST(sum"), "{bar}");
    assert!(bar.contains("GROUP BY 1)"), "{bar}");
}

#[test]
fn a_split_stack_starts_again_in_each_panel() {
    let split = sql(
        "mark: rectY, x: { bin: a }, y: { count: }, fill: kind, fx: year",
        "stackOffset: normalize\n",
    );
    assert!(
        split.contains("PARTITION BY "),
        "the stack is windowed: {split}"
    );
    assert_eq!(
        split.matches("PARTITION BY ").count(),
        split.matches(", \"year\" ORDER BY").count() + split.matches(", \"year\")").count(),
        "every stack window is over one panel: {split}"
    );
}

/// A band has a bar in every panel, so `limit: 2` is two bands and not two
/// rows, and a selection narrows the rows the ranking is of.
#[test]
fn a_limit_on_a_split_bar_keeps_bands_and_not_rows() {
    let bar = sql(
        "mark: barY, x: site, y: { sum: load }, fx: year, sort: { x: -y, limit: 2 }",
        "",
    );
    assert!(!bar.contains("LIMIT"), "{bar}");
    assert!(bar.contains("PARTITION BY \"site\""), "{bar}");
    assert!(bar.contains("__bf_band_rank <= 2"), "{bar}");
}

/// A bar over plain rows ranks a band by its tallest stack, and a stack is the
/// rows of one panel, kept in the order they came in.
#[test]
fn a_split_bar_over_plain_rows_ranks_its_bands_by_their_tallest_stack() {
    let bar = sql(
        "mark: barY, x: site, y: load, fx: year, sort: { x: -y, limit: 2 }",
        "",
    );
    assert!(
        bar.contains("OVER (PARTITION BY \"site\", \"year\") AS __bf_band_stack"),
        "{bar}"
    );
    assert!(
        bar.contains("max(__bf_band_stack) OVER (PARTITION BY \"site\")"),
        "{bar}"
    );
    assert!(bar.contains("__bf_band_rank <= 2"), "{bar}");
    assert!(bar.contains("__bf_band_row ASC"), "{bar}");
    assert!(
        bar.starts_with("SELECT * EXCLUDE (__bf_band_stack"),
        "{bar}"
    );
}

/// The two bands kept are the largest of the selected rows, whether the mark
/// groups its rows or draws them as they come: the selection is applied to the
/// table, beneath the ranking.
#[test]
fn a_selection_narrows_the_rows_a_split_bars_bands_are_ranked_by() {
    for value in ["load", "{ sum: load }"] {
        let yaml = format!(
            "plot:\n- {{ mark: barY, data: {{ from: t, filterBy: $sel }}, x: site, y: {value}, \
             fx: year, sort: {{ x: -y, limit: 2 }} }}\n\
             params:\n  sel: {{ select: crossfilter }}\n"
        );
        let spec = parse_spec(&yaml, Format::Yaml).expect("parses").spec;
        let selected = [(
            "sel".to_string(),
            vec![(
                "elsewhere".to_string(),
                Predicate::Expr("picked = 1".to_string()),
            )],
        )];
        // Sampled or not. A mark that groups its rows is never sampled.
        for rate in [None, SampleRate::from_exponent(4)] {
            let sql = emit_query_sampled(&spec, 0, None, Some(&selected), &[], rate)
                .expect("emits")
                .sql;
            let at = |text: &str| sql.find(text).unwrap_or_else(|| panic!("{text}: {sql}"));
            // An inner query is written after the columns of the one around it.
            assert!(at("picked = 1") > at("__bf_band_top"), "{sql}");
            assert!(at("picked = 1") < at("__bf_band_rank <= 2"), "{sql}");
            assert_eq!(
                sql.contains("hash(_s)"),
                rate.is_some() && value == "load",
                "{sql}"
            );
        }
    }
}

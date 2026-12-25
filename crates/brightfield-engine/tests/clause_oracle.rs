//! The clauses a pick, a search and a list choice publish, run in DuckDB: which
//! rows each keeps, and which views each leaves alone under a crossfilter.

use brightfield_engine::{Engine, RecordBatch, SqlPredicate as Predicate};
use brightfield_spec::analysis::{analyse_spec, ComponentPath};
use brightfield_spec::contributor::{contributor, Spares};
use brightfield_spec::{parse_spec, Format};
use brightfield_sql::clause::{ListMatch, MatchMethod};
use brightfield_sql::ir::ScalarValue;
use duckdb::Connection;

fn conn() -> Connection {
    let c = Connection::open_in_memory().expect("duckdb");
    c.execute_batch(
        "CREATE TABLE t AS SELECT * FROM (VALUES
            (1, 'Ann', 1.5, DATE '2024-01-01', true,  ['red', 'big']),
            (2, 'ann b', 2.5, DATE '2024-01-02', false, ['red']),
            (3, 'O''Hara', NULL, NULL, true, ['big']),
            (4, NULL, 1.5, DATE '2024-01-01', NULL, NULL)
         ) AS v(id, name, score, day, ok, tags)",
    )
    .expect("rows");
    c
}

/// The ids of the rows `predicate` keeps.
fn kept(predicate: &Predicate) -> Vec<i32> {
    let c = conn();
    let sql = format!("SELECT id FROM t WHERE {predicate} ORDER BY id");
    let mut q = c.prepare(&sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    let rows = q
        .query_map([], |r| r.get(0))
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    rows.map(|r| r.expect("an id")).collect()
}

fn points(fields: &[&str], tuples: Vec<Vec<Option<ScalarValue>>>) -> Predicate {
    Predicate::PointSet {
        fields: fields.iter().map(|f| (*f).to_string()).collect(),
        tuples,
    }
}

fn text(s: &str) -> Option<ScalarValue> {
    Some(ScalarValue::Text(s.to_string()))
}

#[test]
fn a_point_set_over_one_field_matches_nulls_and_quotes() {
    assert_eq!(kept(&points(&["name"], vec![vec![text("Ann")]])), [1]);
    assert_eq!(kept(&points(&["name"], vec![vec![text("O'Hara")]])), [3]);
    assert_eq!(kept(&points(&["name"], vec![vec![None]])), [4]);
    assert_eq!(
        kept(&points(&["name"], vec![vec![text("Ann")], vec![None]])),
        [1, 4]
    );
    let yes = vec![vec![Some(ScalarValue::Bool(true))]];
    assert_eq!(kept(&points(&["ok"], yes)), [1, 3]);
}

#[test]
fn a_point_set_over_several_fields_matches_the_tuple_and_not_each_value() {
    let day = |d: i64| Some(ScalarValue::TimestampMicros(d * 86_400_000_000));
    // 2024-01-01 is day 19723.
    let one = vec![day(19_723), Some(ScalarValue::Float(1.5))];
    assert_eq!(kept(&points(&["day", "score"], vec![one.clone()])), [1, 4]);
    // Row 1's day with row 2's score is no row.
    let crossed = vec![day(19_723), Some(ScalarValue::Float(2.5))];
    assert!(kept(&points(&["day", "score"], vec![crossed])).is_empty());
    assert_eq!(
        kept(&points(&["day", "score"], vec![one, vec![None, None]])),
        [1, 3, 4]
    );
}

#[test]
fn a_point_set_of_no_tuples_keeps_no_row() {
    assert!(kept(&points(&["name"], vec![])).is_empty());
    assert!(kept(&points(&["name", "score"], vec![])).is_empty());
}

#[test]
fn a_match_ignores_case() {
    let ask = |method, text: &str| {
        kept(&Predicate::Match {
            column: "name".to_string(),
            method,
            text: text.to_string(),
        })
    };
    assert_eq!(ask(MatchMethod::Contains, "ANN"), [1, 2]);
    assert_eq!(ask(MatchMethod::Prefix, "o'"), [3]);
    assert_eq!(ask(MatchMethod::Suffix, "B"), [2]);
    assert_eq!(ask(MatchMethod::Regexp, "^ann$"), [1]);
    // Names with no digit and no space, which `\d` and `\s` would refuse.
    assert_eq!(ask(MatchMethod::Regexp, r"^\D+$"), [1, 2, 3]);
    assert_eq!(ask(MatchMethod::Regexp, r"^\S+$"), [1, 3]);
}

#[test]
fn a_list_choice_asks_for_any_or_all() {
    let ask = |how| {
        kept(&Predicate::ListContains {
            column: "tags".to_string(),
            how,
            values: ["red", "big"]
                .map(|v| ScalarValue::Text(v.to_string()))
                .to_vec(),
        })
    };
    assert_eq!(ask(ListMatch::Any), [1, 2, 3]);
    assert_eq!(ask(ListMatch::All), [1]);
}

/// Two plots over one crossfilter: marks 0 and 1 in the first, 2 in the second.
const LINKED: &str = "
params: { pick: { select: crossfilter } }
data: { t: [{ a: 1, b: 1 }, { a: 2, b: 2 }, { a: 3, b: 3 }] }
hconcat:
- plot:
  - { mark: dot, data: { from: t, filterBy: $pick }, x: a, y: b }
  - { mark: line, data: { from: t, filterBy: $pick }, x: a, y: b }
- plot:
  - { mark: dot, data: { from: t, filterBy: $pick }, x: a, y: b }
";

/// Rows each mark draws once `clauses` are held.
fn drawn(clauses: Vec<(ComponentPath, Predicate)>) -> Vec<usize> {
    drawn_from(LINKED, "pick", clauses)
}

/// Rows each mark of `yaml` draws once `selection` holds `clauses`.
fn drawn_from(yaml: &str, selection: &str, clauses: Vec<(ComponentPath, Predicate)>) -> Vec<usize> {
    let spec = parse_spec(yaml, Format::Yaml).expect("parses").spec;
    let analysis = analyse_spec(&spec).expect("analyses");
    let mut session = Engine::new()
        .load_spec(spec, analysis, None)
        .expect("loads")
        .session;
    for (name, predicate) in clauses {
        let _ = session.propagate_selection(selection, name, predicate);
    }
    session
        .execute_all()
        .into_iter()
        .map(|rows| {
            let rows: Vec<RecordBatch> = rows.expect("a mark's rows");
            rows.iter().map(RecordBatch::num_rows).sum()
        })
        .collect()
}

fn a_is(n: i64) -> Predicate {
    Predicate::Point {
        column: "\"a\"".to_string(),
        values: vec![ScalarValue::Int(n)],
        meta: None,
    }
}

#[test]
fn a_clause_filters_every_mark_but_the_ones_it_spares() {
    let at = "root/hconcat[0]/plot[2]";
    let from = |spares| vec![(contributor(at, &spares), a_is(1))];
    assert_eq!(drawn(vec![]), [3, 3, 3]);
    assert_eq!(drawn(from(Spares::Plot)), [3, 3, 1]);
    let dot = ComponentPath("root/hconcat[0]/plot[0]/mark[dot]".to_string());
    assert_eq!(drawn(from(Spares::Mark(dot))), [3, 1, 1]);
    assert_eq!(drawn(from(Spares::Nothing)), [1, 1, 1]);
}

#[test]
fn two_interactions_in_one_plot_both_hold() {
    let clause = |i, n| {
        (
            contributor(&format!("root/hconcat[0]/plot[{i}]"), &Spares::Plot),
            a_is(n),
        )
    };
    // `a = 1` and `a = 2` together keep nothing in the other plot. Were they
    // held under one name the second would have replaced the first.
    assert_eq!(drawn(vec![clause(2, 1), clause(3, 2)]), [3, 3, 0]);
}

/// An overview whose brush names a selection the file never declares, and the
/// view it filters.
const UNDECLARED: &str = "
data: { t: [{ a: 1, b: 1 }, { a: 2, b: 2 }, { a: 3, b: 3 }] }
vconcat:
- plot:
  - { mark: dot, data: { from: t }, x: a, y: b }
  - { select: intervalX, as: $brush }
- plot:
  - { mark: dot, data: { from: t, filterBy: $brush }, x: a, y: b }
";

#[test]
fn a_view_follows_a_selection_the_file_does_not_declare() {
    let held = |clauses| drawn_from(UNDECLARED, "brush", clauses);
    let clause = |i, n| {
        let at = format!("root/vconcat[0]/plot[{i}]");
        (contributor(&at, &Spares::Plot), a_is(n))
    };
    assert_eq!(held(vec![]), [3, 3]);
    assert_eq!(held(vec![clause(1, 2)]), [3, 1]);
    // It resolves as `intersect`: two clauses must both hold.
    assert_eq!(held(vec![clause(1, 2), clause(2, 3)]), [3, 0]);
}

/// Two plots that each publish into one `single` selection, and a third that
/// follows it.
const ONE_AT_A_TIME: &str = "
params: { pick: { select: single } }
data: { t: [{ a: 1, b: 1 }, { a: 2, b: 2 }, { a: 2, b: 3 }] }
hconcat:
- plot:
  - { mark: dot, data: { from: t }, x: a, y: b }
- plot:
  - { mark: dot, data: { from: t }, x: a, y: b }
- plot:
  - { mark: dot, data: { from: t, filterBy: $pick }, x: a, y: b }
";

#[test]
fn a_single_selection_holds_only_the_latest_clause() {
    let spec = parse_spec(ONE_AT_A_TIME, Format::Yaml)
        .expect("parses")
        .spec;
    let analysis = analyse_spec(&spec).expect("analyses");
    let mut session = Engine::new()
        .load_spec(spec, analysis, None)
        .expect("loads")
        .session;
    let from = |plot: usize| contributor(&format!("root/hconcat[{plot}]/plot[1]"), &Spares::Plot);

    let _ = session.propagate_selection("pick", from(0), a_is(1));
    let _ = session.propagate_selection("pick", from(1), a_is(2));
    let held = &session.current_selections()["pick"];
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0].0, from(1));

    // Clearing from the plot whose clause was replaced empties it too: any
    // update to a `single` selection replaces all it held.
    let _ = session.clear_selection("pick", from(0));
    let held = session.current_selections().get("pick");
    assert!(held.is_none_or(Vec::is_empty), "{held:?}");
}

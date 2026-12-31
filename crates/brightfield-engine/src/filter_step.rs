//! **Reading a SQL step as a filter**: whether a step's statement keeps some
//! of one table's rows and drops the rest, and the query that reads the rows
//! it dropped.
//!
//! The statement is read off DuckDB's own parse tree (`json_serialize_sql`),
//! and the query for the dropped rows is that tree with its select list and
//! its condition changed, written back by `json_deserialize_sql`. So the
//! condition is never cut out of the text, and a table alias it uses still
//! stands.

use std::collections::BTreeSet;

use duckdb::Connection;
use serde_json::Value;

/// A step that filters one table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterStep {
    /// The table it reads, as the statement names it.
    pub table: String,
    /// The query that reads the rows it left out: the table's columns, and any
    /// column the step names and its condition uses, for the rows its condition
    /// is false or missing for. `None` where the condition may say otherwise of
    /// a row when it is asked again, as one on `random()` or `now()` does.
    pub left_out: Option<String>,
}

/// Read `sql`, a step's whole text, as a filter: one statement, whose query
/// reads one table under a `WHERE` and gives a row for each row it keeps.
/// `None` for another kind of statement, and for a query that groups, aggregates, limits,
/// samples or removes duplicates, since the rows missing from its answer are
/// not the ones its condition dropped.
///
/// The text is parsed on an in-memory database and none of it is run.
#[must_use]
pub fn filter_step(sql: &str) -> Option<FilterStep> {
    let conn = Connection::open_in_memory().ok()?;
    let query = query_of(&conn, sql)?;
    let mut tree = crate::sql_gate::serialized_sql(&conn, &query).ok()?;
    let node = tree.pointer("/statements/0/node")?;
    if !keeps_rows_of_one_table(&conn, node) {
        return None;
    }
    let from = &node["from_table"];
    // A run's record names a table without its schema and counts the one in
    // `main`, so another's rows are not known.
    let schema = from["schema_name"].as_str().unwrap_or_default();
    if !absent(&from["catalog_name"]) || !["", "main"].contains(&schema.to_lowercase().as_str()) {
        return None;
    }
    let table = from["table_name"].as_str()?.to_string();

    // `(x) IS NOT TRUE` and `*`, as DuckDB writes them, with the condition put
    // where `x` stands.
    let shape =
        crate::sql_gate::serialized_sql(&conn, "SELECT * FROM t WHERE (x) IS NOT TRUE").ok()?;
    let shape = shape.pointer("/statements/0/node")?;
    let mut condition = shape["where_clause"].clone();
    let node = tree.pointer_mut("/statements/0/node")?;
    if !put_for_column(&mut condition, "x", &node["where_clause"]) {
        return None;
    }
    // DuckDB lets a condition use a name the select list gives, so each it uses
    // is kept beside `*`, with those it is itself made from.
    let mut list = shape["select_list"].as_array()?.clone();
    list.extend(names_used(&condition, node["select_list"].as_array()?));
    node["where_clause"] = condition;
    node["select_list"] = Value::Array(list);
    node["modifiers"] = Value::Array(Vec::new());
    if !says_the_same_again(&conn, &tree, &mut BTreeSet::new()) {
        return Some(FilterStep {
            table,
            left_out: None,
        });
    }
    let left_out = conn
        .query_row(
            "SELECT json_deserialize_sql(?::JSON)::VARCHAR",
            [tree.to_string()],
            |row| row.get::<_, String>(0),
        )
        .ok()?;
    Some(FilterStep {
        table,
        left_out: Some(left_out),
    })
}

/// Names DuckDB reads as the time of the query where no column has them.
const THE_TIME: [&str; 5] = [
    "current_date",
    "current_time",
    "current_timestamp",
    "localtime",
    "localtimestamp",
];

/// Whether `tree` gives the same rows over the same tables each time it is run,
/// going by what DuckDB says of each function it calls. `within` holds the
/// macros whose text is being read, by name and number of arguments.
fn says_the_same_again(
    conn: &Connection,
    tree: &Value,
    within: &mut BTreeSet<(String, usize)>,
) -> bool {
    match tree {
        Value::Array(items) => items
            .iter()
            .all(|item| says_the_same_again(conn, item, within)),
        Value::Object(fields) => {
            let time = tree["class"] == "COLUMN_REF"
                && tree["column_names"].as_array().is_some_and(|path| {
                    let name = path.first().and_then(Value::as_str).unwrap_or_default();
                    path.len() == 1 && THE_TIME.contains(&name.to_lowercase().as_str())
                });
            let called = tree["function_name"].as_str();
            let given = tree["arguments"].as_array().map_or(0, Vec::len);
            !time
                && called.is_none_or(|name| answers_the_same(conn, name, given, within))
                && fields
                    .values()
                    .all(|value| says_the_same_again(conn, value, within))
        }
        _ => true,
    }
}

/// Whether the function `name`, given `given` arguments, answers the same each
/// time. DuckDB marks `+` over times as changing between queries, so one of its
/// forms that does not change is enough. One DuckDB does not answer for is
/// taken to change. A macro that calls one of its own name, as DuckDB's
/// `current_schema` does, is judged by the function under it.
fn answers_the_same(
    conn: &Connection,
    name: &str,
    given: usize,
    within: &mut BTreeSet<(String, usize)>,
) -> bool {
    let name = name.to_lowercase();
    // `age` of one time is its age today, which DuckDB marks as not changing.
    if name == "age" && given == 1 {
        return false;
    }
    // A run parameter is read with `getenv`, which DuckDB has in its command
    // line only, and is replaced by the value the run was given.
    if name == "getenv" {
        return true;
    }
    let found = conn
        .prepare(
            "SELECT stability, macro_definition, len(parameters)::BIGINT FROM duckdb_functions() \
             WHERE lower(function_name) = ?",
        )
        .and_then(|mut found| {
            let rows = found.query_map([&name], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        });
    let Ok(forms) = found else {
        return false;
    };
    let takes_these = |takes: Option<i64>| takes == i64::try_from(given).ok();
    let any_does = forms.iter().any(|(_, _, takes)| takes_these(*takes));
    let this = (name, given);
    let first = within.insert(this.clone());
    let same = forms
        .iter()
        .filter(|(_, _, takes)| !any_does || takes_these(*takes))
        .any(|(stability, text, _)| match text {
            Some(text) => {
                first
                    && crate::sql_gate::serialized_sql(conn, &format!("SELECT {text}"))
                        .is_ok_and(|tree| says_the_same_again(conn, &tree, within))
            }
            None => stability.as_deref() == Some("CONSISTENT"),
        });
    if first {
        within.remove(&this);
    }
    same
}

/// The query of `sql`'s one statement: the statement itself, or what stands
/// after `AS` in a `CREATE TABLE` or `CREATE VIEW`. `None` where a run
/// may not have made or counted the table (`makes_a_table_not_counted`).
fn query_of(conn: &Connection, sql: &str) -> Option<String> {
    if crate::sql_ast::makes_a_table_not_counted(sql) {
        return None;
    }
    let [statement] = crate::sql_ast::split_statements(sql).try_into().ok()?;
    // With the cursor on the statement's first word, the analysis is of the
    // whole query rather than of a part of it.
    let query = crate::sql_ast::analyse_cursor(conn, sql, statement.start).preview_sql;
    (!query.trim().is_empty()).then_some(query)
}

/// Whether nothing stands under `value`.
fn absent(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::String(text) => text.is_empty(),
        Value::Bool(set) => !set,
        _ => false,
    }
}

/// Whether the select `node` gives one row for each row of one table its
/// `WHERE` keeps.
fn keeps_rows_of_one_table(conn: &Connection, node: &Value) -> bool {
    node["type"] == "SELECT_NODE"
        && absent(&node["cte_map"]["map"])
        && node["from_table"]["type"] == "BASE_TABLE"
        && ["sample", "at_clause"]
            .iter()
            .all(|key| absent(&node["from_table"][*key]))
        && !node["where_clause"].is_null()
        && [
            "group_expressions",
            "group_sets",
            "having",
            "sample",
            "qualify",
        ]
        .iter()
        .all(|key| absent(&node[*key]))
        && node["aggregate_handling"] == "STANDARD_HANDLING"
        && node["modifiers"]
            .as_array()
            .is_none_or(|all| all.iter().all(|m| m["type"] == "ORDER_MODIFIER"))
        && !changes_the_row_count(conn, &node["select_list"], &mut BTreeSet::new())
}

/// Whether a function in `list`, outside a subquery, makes the answer's rows
/// something other than one for each row read: an aggregate, or `unnest`. The
/// functions in `asked` have been looked at.
fn changes_the_row_count(conn: &Connection, list: &Value, asked: &mut BTreeSet<String>) -> bool {
    match list {
        Value::Array(items) => items
            .iter()
            .any(|item| changes_the_row_count(conn, item, asked)),
        Value::Object(fields) => {
            if fields.get("class").is_some_and(|class| class == "SUBQUERY") {
                return false;
            }
            let called = fields
                .get("function_name")
                .and_then(Value::as_str)
                .filter(|_| fields.get("class").is_some_and(|c| c == "FUNCTION"));
            called.is_some_and(|name| makes_rows_or_aggregates(conn, name, asked))
                || fields
                    .values()
                    .any(|value| changes_the_row_count(conn, value, asked))
        }
        _ => false,
    }
}

/// Whether the function `name` aggregates or makes rows, itself or, for one of
/// DuckDB's macros, through a function its text calls. One DuckDB does not
/// answer for is taken to, so a step is not read as a filter on a guess. Each
/// name is looked at once: a macro of DuckDB's may call one of its own name in
/// another schema, as `current_schema` does.
fn makes_rows_or_aggregates(conn: &Connection, name: &str, asked: &mut BTreeSet<String>) -> bool {
    let name = name.to_lowercase();
    if ["unnest", "unlist", "generate_subscripts"].contains(&name.as_str()) {
        return true;
    }
    if !asked.insert(name.clone()) {
        return false;
    }
    let found = conn
        .prepare(
            "SELECT function_type, macro_definition FROM duckdb_functions() \
             WHERE lower(function_name) = ?",
        )
        .and_then(|mut found| {
            let rows = found.query_map([&name], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        });
    let Ok(kinds) = found else {
        return true;
    };
    kinds.is_empty()
        || kinds.iter().any(|(kind, text)| match text {
            _ if kind == "aggregate" => true,
            Some(text) => crate::sql_gate::serialized_sql(conn, &format!("SELECT {text}"))
                .map_or(true, |tree| changes_the_row_count(conn, &tree, asked)),
            None => kind.contains("macro"),
        })
}

/// The items of `list` whose names `condition` uses, and those whose names
/// they use in turn, in the list's order. An item that reads a column of its
/// own name is not one: the condition's name is then the table's column, and
/// the item may fail on a row the condition keeps from it, as a cast may.
fn names_used(condition: &Value, list: &[Value]) -> Vec<Value> {
    let mut used = Vec::new();
    column_names(condition, false, &mut used);
    let mut kept = vec![false; list.len()];
    loop {
        let found = list.iter().enumerate().find_map(|(at, item)| {
            let alias = item["alias"].as_str().filter(|alias| !alias.is_empty())?;
            let mut reads = Vec::new();
            column_names(item, true, &mut reads);
            let is_named = |names: &[String]| names.iter().any(|n| n.eq_ignore_ascii_case(alias));
            (!kept[at] && is_named(&used) && !is_named(&reads)).then_some((at, item))
        });
        let Some((at, item)) = found else {
            break;
        };
        kept[at] = true;
        column_names(item, false, &mut used);
    }
    let kept = list.iter().zip(kept).filter(|(_, kept)| *kept);
    kept.map(|(item, _)| item.clone()).collect()
}

/// The columns `tree` names on their own, which may be a select list's names,
/// and with `of_tables` those it names after a table too, without the table.
fn column_names(tree: &Value, of_tables: bool, names: &mut Vec<String>) {
    match tree {
        Value::Array(items) => items
            .iter()
            .for_each(|item| column_names(item, of_tables, names)),
        Value::Object(fields) => {
            if tree["class"] == "COLUMN_REF" {
                let path = tree["column_names"].as_array();
                let path = path.filter(|path| of_tables || path.len() == 1);
                let name = path.and_then(|path| path.last());
                names.extend(name.and_then(Value::as_str).map(str::to_string));
            }
            fields
                .values()
                .for_each(|value| column_names(value, of_tables, names));
        }
        _ => {}
    }
}

/// Put `with` where the column `name` stands in `tree`. Whether it stood there.
fn put_for_column(tree: &mut Value, name: &str, with: &Value) -> bool {
    let is_it = tree["class"] == "COLUMN_REF"
        && tree["column_names"]
            .as_array()
            .is_some_and(|names| names.len() == 1 && names[0] == name);
    if is_it {
        *tree = with.clone();
        return true;
    }
    match tree {
        Value::Array(items) => items
            .iter_mut()
            .any(|item| put_for_column(item, name, with)),
        Value::Object(fields) => fields
            .iter_mut()
            .any(|(_, value)| !value.is_null() && put_for_column(value, name, with)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ids of the rows `step` leaves out of a table of five orders, whose
    /// amounts are 5, 20, missing, 30 and 1.
    fn left_out(step: &str) -> Option<Vec<i32>> {
        let read = filter_step(step)?;
        assert_eq!(read.table, "orders");
        let left_out = read.left_out.expect("the rows can be read again");
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE orders AS SELECT * FROM (VALUES (1, 5), (2, 20), (3, NULL), (4, 30), \
             (5, 1)) t(id, amount)",
        )
        .unwrap();
        let mut rows = conn
            .prepare(&format!("SELECT id FROM ({left_out}) ORDER BY id"))
            .unwrap_or_else(|e| panic!("{left_out}: {e}"));
        let ids = rows.query_map([], |r| r.get(0)).unwrap();
        Some(ids.map(Result::unwrap).collect())
    }

    #[test]
    fn the_rows_left_out_are_those_the_condition_is_false_or_missing_for() {
        for step in [
            "-- generated: filter-rows on orders\nCREATE OR REPLACE TABLE \"big\" AS\nSELECT *\n\
             FROM orders\nWHERE amount > 10;\n",
            "SELECT id, amount * 2 AS twice FROM orders o WHERE o.amount > 10 ORDER BY id",
            "CREATE VIEW big AS SELECT id, upper('a') FROM orders WHERE amount > 10",
            "CREATE TABLE big AS SELECT id, (SELECT max(amount) FROM orders) m FROM orders \
             WHERE amount > 10",
            "CREATE TABLE main.big AS SELECT * FROM main.orders WHERE amount > 10",
            "SELECT id AS n, amount * 2 AS twice FROM orders WHERE Twice > 20",
            "SELECT id, amount * 2 AS twice, twice + 1 AS more FROM orders WHERE more > 21",
            "SELECT id, list_append([1], 2) AS l FROM orders WHERE amount > 10",
            "CREATE TABLE big AS SELECT *, row_number() OVER (ORDER BY id) AS place FROM orders \
             WHERE amount > 10",
        ] {
            assert_eq!(left_out(step), Some(vec![1, 3, 5]), "{step}");
        }
        let either = "CREATE TABLE a AS SELECT * FROM orders WHERE amount > 10 OR id = 1";
        assert_eq!(left_out(either), Some(vec![3, 5]));
    }

    #[test]
    fn a_condition_that_may_change_its_answer_gives_no_query_of_the_rows() {
        for condition in [
            "random() < 0.5",
            "amount > 10 AND day > now() - INTERVAL 7 DAY",
            "day < current_date",
            "day < CURRENT_TIMESTAMP",
            "age(day) > INTERVAL 1 YEAR",
            "id IN (SELECT id FROM orders WHERE random() < 0.5)",
            "no_such_function(id) = 1",
            "current_query() <> 'x'",
            "current_schema() = 'main'",
        ] {
            let read = filter_step(&format!("SELECT * FROM orders WHERE {condition}"));
            let read = read.unwrap_or_else(|| panic!("{condition}"));
            assert_eq!(read.left_out, None, "{condition}");
        }
        let named = "SELECT *, random() AS chance FROM orders WHERE chance < 0.5";
        assert_eq!(filter_step(named).unwrap().left_out, None);
        // What the condition does not use may change as it likes.
        for step in [
            "SELECT id, random() AS chance FROM orders WHERE amount > 10",
            "SELECT id FROM orders WHERE region = getenv('ARC_PARAM_REGION')",
            "SELECT id FROM orders WHERE amount + 1 > 11 AND amount * 2 - 1 > 19",
            "SELECT id FROM orders WHERE amount > 10 AND upper('a') NOT LIKE 'b%' \
             AND coalesce(amount, 0) BETWEEN 11 AND abs(-99)",
        ] {
            let read = filter_step(step).unwrap_or_else(|| panic!("{step}"));
            assert!(read.left_out.is_some(), "{step}");
        }
    }

    /// `amount` in the condition is the table's, so the cast the condition
    /// guards is not made of the rows it left out.
    #[test]
    fn an_item_named_for_the_column_it_reads_is_left_out_of_the_query() {
        for column in ["amount", "o.amount"] {
            let step = format!(
                "SELECT id, CAST(CASE WHEN {column} > 10 THEN '1' ELSE 'no' END AS INT) AS amount \
                 FROM orders o WHERE amount > 10"
            );
            assert_eq!(left_out(&step), Some(vec![1, 3, 5]), "{step}");
            let query = filter_step(&step).unwrap().left_out.unwrap();
            assert!(!query.contains("CASE"), "{query}");
        }
        // A name after a table is the table's column, whatever the list names.
        let step = "SELECT id, CAST(CASE WHEN o.id > 1 THEN '1' ELSE 'no' END AS INT) AS amount, \
                    o.amount * 2 AS twice FROM orders o WHERE twice > 20 AND o.amount > 10";
        assert_eq!(left_out(step), Some(vec![1, 3, 5]));
        let query = filter_step(step).unwrap().left_out.unwrap();
        assert!(!query.contains("CASE"), "{query}");
    }

    /// Some of DuckDB's macros call a function of their own name, so reading
    /// what each calls has to end.
    #[test]
    fn every_macro_of_duckdbs_is_read_to_an_end() {
        let conn = Connection::open_in_memory().unwrap();
        let mut names = conn
            .prepare("SELECT DISTINCT function_name FROM duckdb_functions() WHERE macro_definition IS NOT NULL")
            .unwrap();
        let names: Vec<String> = names
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(names.contains(&"current_schema".to_string()), "{names:?}");
        for name in &names {
            makes_rows_or_aggregates(&conn, name, &mut BTreeSet::new());
        }
        for call in [
            "current_schema()",
            "current_database()",
            "current_catalog()",
        ] {
            let step = format!("SELECT id, {call} AS s FROM orders WHERE amount > 10");
            assert_eq!(left_out(&step), Some(vec![1, 3, 5]), "{step}");
        }
    }

    #[test]
    fn a_step_that_does_more_than_filter_is_not_read_as_a_filter() {
        for step in [
            "CREATE TABLE a AS SELECT * FROM orders",
            "CREATE TABLE a AS SELECT count(*) FROM orders WHERE amount > 10",
            "CREATE TABLE IF NOT EXISTS a AS SELECT * FROM orders WHERE amount > 10",
            "CREATE VIEW IF NOT EXISTS a AS SELECT * FROM orders WHERE amount > 10",
            "CREATE TABLE a AS SELECT * FROM raw.orders WHERE amount > 10",
            "CREATE TABLE a AS SELECT * FROM lake.main.orders WHERE amount > 10",
            "CREATE TABLE tidy.a AS SELECT * FROM orders WHERE amount > 10",
            "CREATE TEMP TABLE a AS SELECT * FROM orders WHERE amount > 10",
            "CREATE OR REPLACE TEMPORARY TABLE a AS SELECT * FROM orders WHERE amount > 10",
            "CREATE TEMP VIEW a AS SELECT * FROM orders WHERE amount > 10",
            "CREATE TABLE a AS SELECT id, sum(amount) FROM orders WHERE amount > 10 GROUP BY id",
            "CREATE TABLE a AS SELECT DISTINCT amount FROM orders WHERE amount > 10",
            "CREATE TABLE a AS SELECT * FROM orders WHERE amount > 10 LIMIT 1",
            "CREATE TABLE a AS SELECT unnest([1, 2]) FROM orders WHERE amount > 10",
            "CREATE TABLE a AS SELECT weighted_avg(amount, id) FROM orders WHERE amount > 10",
            "CREATE TABLE a AS SELECT wavg(amount, id) FROM orders WHERE amount > 10",
            "CREATE TABLE a AS SELECT geomean(amount) FROM orders WHERE amount > 10",
            "CREATE TABLE a AS SELECT id, regexp_split_to_table('a,b', ',') FROM orders \
             WHERE amount > 10",
            "CREATE TABLE a AS SELECT * FROM orders JOIN b USING (id) WHERE amount > 10",
            "CREATE TABLE a AS WITH o AS (SELECT 1 AS n) SELECT * FROM o WHERE n > 1",
            "CREATE TABLE a AS SELECT * FROM orders WHERE amount > 10 UNION SELECT * FROM orders",
            "CREATE TABLE a AS SELECT * FROM orders WHERE amount > 10; DROP TABLE orders",
            "COPY orders TO 'x.csv'",
            "not sql",
            "",
        ] {
            assert_eq!(filter_step(step), None, "{step}");
        }
    }
}

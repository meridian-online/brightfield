//! Which column of the loaded table each column of a preview's result is taken
//! from.
//!
//! A column's representation (percent, currency, a date format) is recorded on
//! the column it was typed on, and a statement or a step is free to put another
//! value under that name. So a result column takes a representation from the
//! column it is read from, whatever either is called.
//!
//! DuckDB answers this itself. Each step's query is bound, on the connection
//! that ran it, by `json_serialize_plan`, and the bound plan is walked from its
//! result down to the tables it scans, position by position. Names are read from
//! the tables the steps made, so `*`, `RENAME`, `BY NAME` and names given twice
//! come out as DuckDB made them. A column that is computed, and a plan with an
//! operator this walk does not know, carry nothing: a column that loses its
//! format shows the stored value, while one that keeps a format it should not
//! shows a wrong one.
//!
//! The plan's JSON is DuckDB's own and may change between releases; the tests
//! below run it on the pinned one.

use std::collections::BTreeMap;

use duckdb::Connection;
use serde_json::Value;

use crate::preview::PreviewOp;
use crate::sql_ast::{lex_sql, split_statements, SqlTokenKind};

/// For each result column that is taken from a column of the loaded table, the
/// result column's lowercase name and that column's name.
pub type ColumnSources = BTreeMap<String, String>;

/// A plan operator's output columns, by position.
type Positions = Vec<Option<String>>;

/// The tables the steps have made, by lowercase name.
type Tables = BTreeMap<String, ColumnSources>;

/// Where the columns of the last step of `chain` come from, the steps having
/// been run on `conn` over the loaded table `root`: the steps after the load,
/// without the casts' step a load may begin with. With no step, or only
/// conditions and orders, that is the loaded table's own columns. A step that
/// cannot be bound carries nothing.
pub(crate) fn column_sources(
    conn: &Connection,
    root: &str,
    chain: &[(String, PreviewOp)],
) -> ColumnSources {
    let loaded = column_names(conn, root)
        .into_iter()
        .flatten()
        .map(|name| (name.to_lowercase(), name))
        .collect();
    let mut previous = root.to_lowercase();
    let mut last = previous.clone();
    let mut tables: Tables = BTreeMap::from([(previous.clone(), loaded)]);
    for (name, op) in chain {
        let name = name.to_lowercase();
        let made = match op {
            PreviewOp::Where(_) | PreviewOp::OrderBy(_) => {
                tables.get(&previous).cloned().unwrap_or_default()
            }
            PreviewOp::Statement(sql) => {
                let traced = trace(conn, sql, &tables, &name);
                named(traced, column_names(conn, &name))
            }
            PreviewOp::Sink { preview_sql, .. } => sink(conn, preview_sql, &tables),
            PreviewOp::Model(text) => model(conn, text, &name, &mut tables),
            // It alters tables where they are, which no query here shows.
            PreviewOp::Ddl { .. } => {
                tables.clear();
                ColumnSources::new()
            }
            _ => ColumnSources::new(),
        };
        tables.insert(name.clone(), made);
        last.clone_from(&name);
        // A sink makes no table for the step after it to read.
        if !matches!(op, PreviewOp::Sink { .. }) {
            previous = name;
        }
    }
    tables.remove(&last).unwrap_or_default()
}

/// The columns of the table `table`, in order.
pub(crate) fn column_names(conn: &Connection, table: &str) -> Option<Vec<String>> {
    let sql = format!(
        "SELECT column_name FROM (DESCRIBE SELECT * FROM \"{}\")",
        table.replace('"', "\"\"")
    );
    let mut statement = conn.prepare(&sql).ok()?;
    let names = statement.query_map([], |r| r.get::<_, String>(0)).ok()?;
    names.collect::<Result<_, _>>().ok()
}

/// `traced` under the names of the table made from it. Nothing is carried
/// unless there is a position for each name.
fn named(traced: Option<Positions>, names: Option<Vec<String>>) -> ColumnSources {
    let (Some(traced), Some(names)) = (traced, names) else {
        return ColumnSources::new();
    };
    if traced.len() != names.len() {
        return ColumnSources::new();
    }
    names
        .into_iter()
        .zip(traced)
        .filter_map(|(name, source)| Some((name.to_lowercase(), source?)))
        .collect()
}

/// What a sink's query returns, named as the view its rows are read through
/// names them.
fn sink(conn: &Connection, query: &str, tables: &Tables) -> ColumnSources {
    const VIEW: &str = "__bf_traced";
    if crate::read_only_statement(query).is_err()
        || conn
            .execute_batch(&format!("CREATE OR REPLACE TEMP VIEW {VIEW} AS\n{query}"))
            .is_err()
    {
        return ColumnSources::new();
    }
    let names = column_names(conn, VIEW);
    let _ = conn.execute_batch(&format!("DROP VIEW IF EXISTS temp.{VIEW};"));
    named(trace(conn, query, tables, VIEW), names)
}

/// What a model makes under `step`: each `CREATE OR REPLACE TABLE .. AS` in it
/// is traced in turn. A column is matched by its position, so a later
/// `ALTER TABLE .. RENAME COLUMN` of the step's table needs no reading; a model
/// that does anything else after making it carries nothing.
fn model(conn: &Connection, text: &str, step: &str, tables: &mut Tables) -> ColumnSources {
    let mut made = None;
    for range in split_statements(text) {
        let statement = &text[range];
        let created = statement
            .strip_prefix("CREATE OR REPLACE TABLE \"")
            .and_then(|rest| rest.split_once("\" AS"));
        if let Some((table, query)) = created {
            let table = table.replace("\"\"", "\"");
            let lower = table.to_lowercase();
            let traced = trace(conn, query, tables, &lower);
            let columns = named(traced, column_names(conn, &table));
            if lower == step {
                made = Some(columns.clone());
            }
            tables.insert(lower, columns);
        } else if made.is_some() && !keeps_positions(statement) {
            return ColumnSources::new();
        }
    }
    made.unwrap_or_default()
}

/// Whether `statement` leaves a table's columns where they are: a `COMMIT`, or
/// an `ALTER TABLE .. RENAME COLUMN`.
fn keeps_positions(statement: &str) -> bool {
    let words: Vec<String> = lex_sql(statement)
        .into_iter()
        .filter(|t| {
            !matches!(
                t.kind,
                SqlTokenKind::LineComment | SqlTokenKind::BlockComment
            )
        })
        .map(|t| statement[t.span].to_ascii_uppercase())
        .collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    matches!(
        words.as_slice(),
        ["COMMIT"] | ["ALTER", "TABLE", _, "RENAME", "COLUMN", _, "TO", _]
    )
}

/// Where each column of `query`'s result comes from, by position, or `None`
/// where DuckDB does not bind it or the plan is one this walk does not know.
/// `target` is the table the query's rows are made into: a scan of that name
/// read what stood there before, which is no longer known.
fn trace(conn: &Connection, query: &str, tables: &Tables, target: &str) -> Option<Positions> {
    let sql = format!(
        "SELECT CAST(json_serialize_plan('{}', optimize := false) AS VARCHAR)",
        query.replace('\'', "''")
    );
    let json: String = conn.query_row(&sql, [], |r| r.get(0)).ok()?;
    let tree: Value = serde_json::from_str(&json).ok()?;
    let [plan] = tree.get("plans")?.as_array()?.as_slice() else {
        return None;
    };
    Walk {
        tables,
        target,
        ctes: BTreeMap::new(),
    }
    .operator(plan)
}

/// One walk of a bound plan.
struct Walk<'a> {
    tables: &'a Tables,
    target: &'a str,
    /// The columns of each `WITH` query, by the plan's index for it.
    ctes: BTreeMap<u64, Positions>,
}

impl Walk<'_> {
    /// The output columns of the plan operator `node`.
    fn operator(&mut self, node: &Value) -> Option<Positions> {
        let kind = node["type"].as_str()?;
        match kind {
            "LOGICAL_GET" => Some(self.scan(node)),
            "LOGICAL_DUMMY_SCAN" => Some(vec![None]),
            "LOGICAL_EMPTY_RESULT" => Some(vec![None; node["chunk_types"].as_array()?.len()]),
            "LOGICAL_PROJECTION" => {
                let below = self.child(node, 0)?;
                Some(taken(&node["expressions"], &below))
            }
            "LOGICAL_FILTER" | "LOGICAL_ORDER_BY" => {
                let below = self.child(node, 0)?;
                Some(projected(below, &node["projection_map"]))
            }
            "LOGICAL_LIMIT" | "LOGICAL_TOP_N" | "LOGICAL_DISTINCT" | "LOGICAL_SAMPLE" => {
                self.child(node, 0)
            }
            "LOGICAL_WINDOW" | "LOGICAL_UNNEST" => {
                let mut columns = self.child(node, 0)?;
                let added = node["expressions"].as_array()?.len();
                columns.extend(std::iter::repeat_n(None, added));
                Some(columns)
            }
            "LOGICAL_AGGREGATE_AND_GROUP_BY" => {
                let below = self.child(node, 0)?;
                let mut columns = taken(&node["groups"], &below);
                let added = ["expressions", "grouping_functions"]
                    .iter()
                    .map(|key| node[*key].as_array().map_or(0, Vec::len))
                    .sum();
                columns.extend(std::iter::repeat_n(None, added));
                Some(columns)
            }
            "LOGICAL_CROSS_PRODUCT" | "LOGICAL_POSITIONAL_JOIN" => {
                let mut columns = self.child(node, 0)?;
                columns.extend(self.child(node, 1)?);
                Some(columns)
            }
            "LOGICAL_COMPARISON_JOIN" | "LOGICAL_ANY_JOIN" | "LOGICAL_ASOF_JOIN" => self.join(node),
            "LOGICAL_UNION" | "LOGICAL_EXCEPT" | "LOGICAL_INTERSECT" => self.set_operation(node),
            "LOGICAL_MATERIALIZED_CTE" => {
                let held = self.child(node, 0)?;
                self.ctes.insert(node["table_index"].as_u64()?, held);
                self.child(node, 1)
            }
            "LOGICAL_CTE_REF" => {
                let width = node["chunk_types"].as_array()?.len();
                let held = self.ctes.get(&node["cte_index"].as_u64()?)?;
                (held.len() >= width).then(|| held[..width].to_vec())
            }
            _ => None,
        }
    }

    fn child(&mut self, node: &Value, at: usize) -> Option<Positions> {
        self.operator(node["children"].as_array()?.get(at)?)
    }

    /// The columns a scan reads of a table a step made or the loaded one.
    fn scan(&self, node: &Value) -> Positions {
        let table = node["function_data"]["table"]
            .as_str()
            .map(str::to_lowercase)
            .filter(|table| table != self.target);
        let held = table.and_then(|table| self.tables.get(&table));
        let columns = node["column_indexes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|column| {
                let at = usize::try_from(column["index"].as_u64()?).ok()?;
                let name = node["names"].get(at)?.as_str()?;
                held?.get(&name.to_lowercase()).cloned()
            })
            .collect();
        projected(columns, &node["projection_ids"])
    }

    fn join(&mut self, node: &Value) -> Option<Positions> {
        let mut left = projected(self.child(node, 0)?, &node["left_projection_map"]);
        let right = projected(self.child(node, 1)?, &node["right_projection_map"]);
        match node["join_type"].as_str()? {
            "INNER" | "LEFT" | "RIGHT" | "OUTER" | "SINGLE" => left.extend(right),
            "SEMI" | "ANTI" => {}
            "RIGHT_SEMI" | "RIGHT_ANTI" => return Some(right),
            "MARK" => left.push(None),
            _ => return None,
        }
        Some(left)
    }

    /// A column is carried where each side takes that position from the same
    /// source. DuckDB has put the sides of a `BY NAME` in one order already.
    fn set_operation(&mut self, node: &Value) -> Option<Positions> {
        let mut sides = node["children"].as_array()?.iter();
        let mut columns = self.operator(sides.next()?)?;
        for side in sides {
            let side = self.operator(side)?;
            if side.len() != columns.len() {
                return None;
            }
            for (column, other) in columns.iter_mut().zip(side) {
                if *column != other {
                    *column = None;
                }
            }
        }
        Some(columns)
    }
}

/// What each of `expressions` is taken from, over the columns `below`: only a
/// bare reference is taken from anything.
fn taken(expressions: &Value, below: &[Option<String>]) -> Positions {
    expressions
        .as_array()
        .into_iter()
        .flatten()
        .map(|expression| {
            if expression["expression_class"] != "BOUND_REF" {
                return None;
            }
            let at = usize::try_from(expression["index"].as_u64()?).ok()?;
            below.get(at)?.clone()
        })
        .collect()
}

/// `columns` as the positions in `map` pick them, or each of them when `map`
/// is empty.
fn projected(columns: Positions, map: &Value) -> Positions {
    match map.as_array() {
        Some(map) if !map.is_empty() => map
            .iter()
            .map(|at| {
                let at = usize::try_from(at.as_u64()?).ok()?;
                columns.get(at)?.clone()
            })
            .collect(),
        _ => columns,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `chain` over `t`, which has `share`, `price` and `town`, beside
    /// `other`, which has its own `share`, and traces it.
    fn traced(chain: &[(&str, PreviewOp)]) -> Vec<(String, String)> {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(
            "CREATE TABLE t(share DOUBLE, price DOUBLE, town VARCHAR);\
             CREATE TABLE other(share DOUBLE, id BIGINT);",
        )
        .expect("tables");
        for (name, op) in chain {
            let sql = match op {
                PreviewOp::Statement(sql) => format!("CREATE TABLE \"{name}\" AS {sql}"),
                PreviewOp::Model(text) => text.clone(),
                _ => continue,
            };
            conn.execute_batch(&sql)
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
        let chain: Vec<_> = chain
            .iter()
            .map(|(name, op)| ((*name).to_owned(), op.clone()))
            .collect();
        column_sources(&conn, "t", &chain).into_iter().collect()
    }

    fn carried(sql: &str) -> Vec<(String, String)> {
        traced(&[("s", PreviewOp::Statement(sql.to_owned()))])
    }

    /// `pairs` in the order a map by column gives them.
    fn of(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(column, source)| ((*column).to_owned(), (*source).to_owned()))
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .collect()
    }

    const ALL: [(&str, &str); 3] = [("price", "price"), ("share", "share"), ("town", "town")];

    #[test]
    fn a_computed_column_is_taken_from_nothing() {
        assert_eq!(carried("SELECT share * 100 AS share FROM t"), of(&[]));
        assert_eq!(
            carried("SELECT share * 100 AS share, share AS part FROM t"),
            of(&[("part", "share")])
        );
        for sql in [
            "SELECT coalesce(a.share, b.share) AS share FROM t a, t b",
            "SELECT max(share) AS share FROM t",
            "SELECT share + 0 AS share FROM t",
            "SELECT lag(share) OVER () AS share FROM t",
            "SELECT share FROM other",
        ] {
            assert_eq!(carried(sql), of(&[]), "{sql}");
        }
    }

    #[test]
    fn a_column_is_followed_through_the_ways_of_reading_it() {
        for sql in [
            "SELECT * FROM t",
            "SELECT * FROM t WHERE share > 0 ORDER BY price LIMIT 5",
            "SELECT DISTINCT * FROM t",
            "WITH c AS (SELECT * FROM t) SELECT * FROM c",
            "WITH c AS MATERIALIZED (SELECT * FROM t) SELECT * FROM c",
            "SELECT * FROM (SELECT * FROM t) AS u",
            "SELECT * FROM t UNION ALL SELECT * FROM t",
            "SELECT * FROM t EXCEPT SELECT * FROM t WHERE share > 0",
            "SELECT t.* FROM t SEMI JOIN other USING (share)",
        ] {
            assert_eq!(carried(sql), of(&ALL), "{sql}");
        }
        assert_eq!(
            carried("SELECT share AS rate, count(*) AS n FROM t GROUP BY share"),
            of(&[("rate", "share")])
        );
        assert_eq!(
            carried("SELECT town, price FROM t WHERE share IN (SELECT share FROM other)"),
            of(&[("price", "price"), ("town", "town")])
        );
    }

    /// Names two sides both give are told apart as the made table tells them.
    #[test]
    fn a_name_given_twice_keeps_each_columns_source() {
        assert_eq!(
            carried("SELECT o.*, t.share FROM other o, t"),
            of(&[("share_1", "share")])
        );
        assert_eq!(
            carried("SELECT o.*, t.* REPLACE (t.share AS price) FROM other o, t"),
            of(&[("price", "share"), ("share_1", "share"), ("town", "town")])
        );
        assert_eq!(
            carried("SELECT *, share AS town FROM t"),
            of(&[
                ("price", "price"),
                ("share", "share"),
                ("town", "town"),
                ("town_1", "share")
            ])
        );
        assert_eq!(
            carried(
                "SELECT * FROM (SELECT price FROM t UNION BY NAME \
                 SELECT share * 100 AS share FROM t LIMIT 1) AS u, t"
            ),
            of(&[("price_1", "price"), ("share_1", "share"), ("town", "town")])
        );
    }

    #[test]
    fn renames_and_alias_lists_are_duckdbs_to_work_out() {
        assert_eq!(
            carried("SELECT * RENAME (share AS price, price AS share) FROM t"),
            of(&[("price", "share"), ("share", "price"), ("town", "town")])
        );
        assert_eq!(
            carried("SELECT * FROM t AS x(a, b)"),
            of(&[("a", "share"), ("b", "price"), ("town", "town")])
        );
    }

    #[test]
    fn a_set_operation_carries_where_its_sides_agree() {
        assert_eq!(
            carried("SELECT share, price FROM t UNION ALL SELECT price, share FROM t"),
            of(&[])
        );
        assert_eq!(
            carried("SELECT share, price FROM t UNION BY NAME SELECT price, share FROM t"),
            of(&[("price", "price"), ("share", "share")])
        );
    }

    /// The text of arc's rename, as it records it, then the shape of an unsaved
    /// cleaned join.
    #[test]
    fn a_models_statements_are_followed() {
        let renamed = PreviewOp::Model(
            "BEGIN TRANSACTION;\nCREATE OR REPLACE TABLE \"a\" AS\nSELECT *\nFROM t;\n\
             ALTER TABLE \"a\" RENAME COLUMN share TO \"part\";\nCOMMIT;\n"
                .to_owned(),
        );
        assert_eq!(
            traced(&[("a", renamed.clone())]),
            of(&[("part", "share"), ("price", "price"), ("town", "town")])
        );
        let after = PreviewOp::Statement("SELECT part AS rate FROM a".to_owned());
        assert_eq!(
            traced(&[("a", renamed), ("b", after)]),
            of(&[("rate", "share")])
        );
        let cleaned = PreviewOp::Model(
            "-- cleaned\nCREATE OR REPLACE TABLE \"l\" AS\nSELECT * FROM t;\n\
             CREATE OR REPLACE TABLE \"s\" AS\nSELECT * FROM l;\n"
                .to_owned(),
        );
        assert_eq!(traced(&[("s", cleaned)]), of(&ALL));
        let dropped = PreviewOp::Model(
            "CREATE OR REPLACE TABLE \"d\" AS SELECT * FROM t;\n\
             ALTER TABLE \"d\" DROP COLUMN share;\n"
                .to_owned(),
        );
        assert_eq!(traced(&[("d", dropped)]), of(&[]));
    }

    #[test]
    fn a_plan_the_walk_does_not_know_carries_nothing() {
        assert_eq!(
            carried(
                "WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r WHERE n < 3) \
                 SELECT * FROM r, t"
            ),
            of(&[])
        );
    }

    #[test]
    fn a_condition_and_no_step_keep_the_loaded_columns() {
        assert_eq!(traced(&[]), of(&ALL));
        assert_eq!(
            traced(&[("f", PreviewOp::Where("share > 0".to_owned()))]),
            of(&ALL)
        );
    }
}

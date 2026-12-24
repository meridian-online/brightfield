//! Which column each column of a previewed step is taken from, so that what is
//! known about a column of a table (how it is shown) follows the column into a
//! step's result rather than its name.
//!
//! A column is carried only where DuckDB's parse tree shows it taken as it is:
//! a column reference, under its own name or another, or a `*` over relations
//! whose columns are carried. It is read through `WITH`, subqueries, joins,
//! set operations and the steps before it in the chain. A computed column, and
//! a column out of a form this reading does not follow (a table function,
//! `PIVOT`, `COLUMNS(…)`, a column alias list), is not carried: a column that
//! loses its format shows the stored value, while one that keeps a format it
//! should not shows a wrong one.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::preview::PreviewOp;
use crate::sql_gate::serialized_sql;

/// A relation's columns by lowercase name: `Some` for one carried from a
/// source column, `None` for one known to be made some other way, which keeps
/// a same-named source column elsewhere in the relation from being assumed.
type Columns<T> = BTreeMap<String, Option<T>>;

/// The tables and `WITH` names a statement can read, by lowercase name.
type Tables<T> = BTreeMap<String, Columns<T>>;

/// The entries of `values`, which are per column of the table `table`, that
/// reach the result of the last step of `chain`, keyed by the result column's
/// lowercase name. `root` is the table the first step reads; it is `table`
/// except when a chain starts from another file, whose columns carry nothing.
///
/// It parses on a fresh in-memory database, and nothing is bound or run.
#[must_use]
pub fn columns_by_source<T: Clone + PartialEq>(
    table: &str,
    values: &BTreeMap<String, T>,
    root: &str,
    chain: &[(String, PreviewOp)],
) -> BTreeMap<String, T> {
    if values.is_empty() {
        return BTreeMap::new();
    }
    let Ok(conn) = duckdb::Connection::open_in_memory() else {
        return BTreeMap::new();
    };
    let mut tables: Tables<T> = BTreeMap::new();
    tables.insert(
        table.to_lowercase(),
        values
            .iter()
            .map(|(name, v)| (name.to_lowercase(), Some(v.clone())))
            .collect(),
    );
    let mut last = tables
        .get(&root.to_lowercase())
        .cloned()
        .unwrap_or_default();
    let read = |sql: &str, tables: &Tables<T>| -> Option<Columns<T>> {
        let tree = serialized_sql(&conn, sql).ok()?;
        match tree.get("statements")?.as_array()?.as_slice() {
            [statement] => Some(query(&statement["node"], tables)),
            _ => None,
        }
    };
    for (name, op) in chain {
        last = match op {
            PreviewOp::Where(_) | PreviewOp::OrderBy(_) => last,
            PreviewOp::Statement(sql) => read(sql, &tables).unwrap_or_default(),
            // arc's model for a step: a `CREATE … AS` over one query is read
            // as the query. A model of several statements alters its table in
            // place, and is left with the columns of the step before it.
            PreviewOp::Model(model) => model_query(model, name)
                .and_then(|sql| read(sql, &tables))
                .unwrap_or(last),
            PreviewOp::Sink { preview_sql, .. } => read(preview_sql, &tables).unwrap_or_default(),
            _ => Columns::new(),
        };
        tables.insert(name.to_lowercase(), last.clone());
    }
    last.into_iter()
        .filter_map(|(name, v)| Some((name, v?)))
        .collect()
}

/// The query of a model that makes `step`'s table with `CREATE OR REPLACE
/// TABLE "<step>" AS`.
fn model_query<'a>(model: &'a str, step: &str) -> Option<&'a str> {
    let create = format!(
        "CREATE OR REPLACE TABLE \"{}\" AS",
        step.replace('"', "\"\"")
    );
    model.split_once(&create).map(|(_, query)| query)
}

/// Add column `name`, taken from `source`. Two that disagree under one name
/// leave it carried from neither.
fn add<T: PartialEq>(columns: &mut Columns<T>, name: String, source: Option<T>) {
    match columns.entry(name) {
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(source);
        }
        std::collections::btree_map::Entry::Occupied(mut entry) => {
            if *entry.get() != source {
                entry.insert(None);
            }
        }
    }
}

/// The columns a query node returns, reading `tables`.
fn query<T: Clone + PartialEq>(node: &Value, tables: &Tables<T>) -> Columns<T> {
    let mut tables = tables.clone();
    for entry in node["cte_map"]["map"].as_array().into_iter().flatten() {
        let Some(name) = entry["key"].as_str() else {
            continue;
        };
        let listed = entry["value"]["aliases"]
            .as_array()
            .is_some_and(|a| !a.is_empty());
        let columns = if listed {
            Columns::new()
        } else {
            query(&entry["value"]["query_node"], &tables)
        };
        tables.insert(name.to_lowercase(), columns);
    }
    match node["type"].as_str() {
        Some("SELECT_NODE") => select(node, &tables),
        Some("SET_OPERATION_NODE") => {
            let children: Vec<Columns<T>> = node["children"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|child| query(child, &tables))
                .collect();
            let Some((first, rest)) = children.split_first() else {
                return Columns::new();
            };
            first
                .iter()
                .map(|(name, source)| {
                    let agreed = rest.iter().all(|other| other.get(name) == Some(source));
                    (name.clone(), source.clone().filter(|_| agreed))
                })
                .collect()
        }
        _ => Columns::new(),
    }
}

/// The relations a `FROM` names, each with the name a reference qualifies it
/// by.
fn relations<T: Clone + PartialEq>(
    from: &Value,
    tables: &Tables<T>,
    out: &mut Vec<(String, Columns<T>)>,
) {
    let alias = from["alias"].as_str().filter(|a| !a.is_empty());
    let renamed = from["column_name_alias"]
        .as_array()
        .is_some_and(|a| !a.is_empty());
    let (name, columns) = match from["type"].as_str() {
        Some("JOIN") => {
            relations(&from["left"], tables, out);
            relations(&from["right"], tables, out);
            return;
        }
        Some("BASE_TABLE") => {
            let table = from["table_name"].as_str().unwrap_or("").to_lowercase();
            let columns = tables.get(&table).cloned().unwrap_or_default();
            (alias.map_or(table, str::to_lowercase), columns)
        }
        Some("SUBQUERY") => (
            alias.unwrap_or("").to_lowercase(),
            query(&from["subquery"]["node"], tables),
        ),
        _ => return,
    };
    out.push((name, if renamed { Columns::new() } else { columns }));
}

/// The columns a `SELECT` returns, reading `tables`.
fn select<T: Clone + PartialEq>(node: &Value, tables: &Tables<T>) -> Columns<T> {
    let mut from = Vec::new();
    relations(&node["from_table"], tables, &mut from);
    let mut out = Columns::new();
    for item in node["select_list"].as_array().into_iter().flatten() {
        let alias = item["alias"]
            .as_str()
            .filter(|a| !a.is_empty())
            .map(str::to_lowercase);
        match item["class"].as_str() {
            Some("STAR") if alias.is_none() => star(item, &from, &mut out),
            Some("COLUMN_REF") => {
                let parts = parts(item);
                if let Some(name) = alias.or_else(|| parts.last().cloned()) {
                    add(&mut out, name, referenced(&parts, &from));
                }
            }
            // A computed column with no alias is named by its own text, which
            // no source column is.
            _ => {
                if let Some(name) = alias {
                    add(&mut out, name, None);
                }
            }
        }
    }
    out
}

/// A column reference's name parts, lowercased.
fn parts(reference: &Value) -> Vec<String> {
    reference["column_names"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_lowercase)
        .collect()
}

/// What the column reference `parts` is carried from, among the relations of
/// `from`. A qualifier that names none of them (a struct's field) is carried
/// from nothing.
fn referenced<T: Clone + PartialEq>(parts: &[String], from: &[(String, Columns<T>)]) -> Option<T> {
    let (qualifier, column) = match parts {
        [column] => (None, column),
        [qualifier, column] => (Some(qualifier), column),
        _ => return None,
    };
    let mut found = Columns::new();
    for (name, columns) in from {
        if qualifier.is_some_and(|q| q != name) {
            continue;
        }
        if let Some(source) = columns.get(column) {
            add(&mut found, column.clone(), source.clone());
        }
    }
    found.remove(column).flatten()
}

/// Add the columns `*` or `relation.*` stands for, after its `EXCLUDE`,
/// `REPLACE` and `RENAME`.
fn star<T: Clone + PartialEq>(item: &Value, from: &[(String, Columns<T>)], out: &mut Columns<T>) {
    // `COLUMNS(…)` chooses its columns by a pattern or a lambda.
    if item["columns"].as_bool() == Some(true) {
        return;
    }
    let relation = item["relation_name"]
        .as_str()
        .filter(|r| !r.is_empty())
        .map(str::to_lowercase);
    let mut columns = Columns::new();
    for (name, held) in from {
        if relation.as_ref().is_some_and(|r| r != name) {
            continue;
        }
        for (column, source) in held {
            add(&mut columns, column.clone(), source.clone());
        }
    }
    for excluded in item["exclude_list"].as_array().into_iter().flatten() {
        if let Some(name) = excluded.as_str() {
            columns.remove(&name.to_lowercase());
        }
    }
    for excluded in item["qualified_exclude_list"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let Some(name) = excluded["column"].as_str() {
            columns.remove(&name.to_lowercase());
        }
    }
    for replaced in item["replace_list"].as_array().into_iter().flatten() {
        let Some(name) = replaced["key"].as_str() else {
            continue;
        };
        let value = &replaced["value"];
        let source = (value["class"] == "COLUMN_REF")
            .then(|| referenced(&parts(value), from))
            .flatten();
        columns.insert(name.to_lowercase(), source);
    }
    for renamed in item["rename_list"].as_array().into_iter().flatten() {
        let (Some(old), Some(new)) = (renamed["key"]["column"].as_str(), renamed["value"].as_str())
        else {
            continue;
        };
        if let Some(source) = columns.remove(&old.to_lowercase()) {
            columns.insert(new.to_lowercase(), source);
        }
    }
    for (name, source) in columns {
        add(out, name, source);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a one-statement chain over `t` carries, where `t` has `share` and
    /// `price` to carry and `town`, which is not among them.
    fn carried(sql: &str) -> Vec<(String, &'static str)> {
        chain_of(&[("s", PreviewOp::Statement(sql.to_owned()))])
    }

    fn chain_of(steps: &[(&str, PreviewOp)]) -> Vec<(String, &'static str)> {
        let values = BTreeMap::from([
            ("share".to_owned(), "percent"),
            ("price".to_owned(), "money"),
        ]);
        let chain: Vec<(String, PreviewOp)> = steps
            .iter()
            .map(|(name, op)| ((*name).to_owned(), op.clone()))
            .collect();
        columns_by_source("t", &values, "t", &chain)
            .into_iter()
            .collect()
    }

    fn of(pairs: &[(&str, &'static str)]) -> Vec<(String, &'static str)> {
        pairs.iter().map(|(n, v)| ((*n).to_owned(), *v)).collect()
    }

    #[test]
    fn a_computed_column_under_a_source_name_carries_nothing() {
        for sql in [
            "SELECT share * 100 AS share FROM t",
            "SELECT CAST(share AS VARCHAR) AS share FROM t",
            "SELECT sum(price) AS price FROM t",
            "SELECT t.share.field AS share FROM t",
            "SELECT * REPLACE (share * 100 AS share) EXCLUDE (price) FROM t",
            "WITH c AS (SELECT share * 100 AS share FROM t) SELECT share FROM c",
            "SELECT * FROM (SELECT share * 100 AS share FROM t)",
            "SELECT share FROM t UNION ALL SELECT share * 100 AS share FROM t",
            "SELECT * FROM (SELECT town AS share FROM t)",
            "SELECT share FROM elsewhere",
            "SELECT share FROM t AS x(share)",
            "SELECT COLUMNS(*) * 100 FROM t",
        ] {
            assert_eq!(carried(sql), of(&[]), "{sql}");
        }
    }

    #[test]
    fn a_column_taken_as_it_is_carries_from_its_source() {
        assert_eq!(
            carried("SELECT price AS share, share AS part, town FROM t"),
            of(&[("part", "percent"), ("share", "money")])
        );
        assert_eq!(
            carried("FROM t"),
            of(&[("price", "money"), ("share", "percent")])
        );
        for sql in [
            "SELECT * EXCLUDE (price) FROM t",
            "SELECT \"SHARE\" FROM T",
            "SELECT x.share FROM t AS x WHERE x.share > 0",
            "WITH c AS (SELECT share FROM t) SELECT * FROM c",
            "SELECT share FROM (SELECT * FROM t) AS u",
            "SELECT share FROM t UNION ALL SELECT share FROM t",
        ] {
            assert_eq!(carried(sql), of(&[("share", "percent")]), "{sql}");
        }
        assert_eq!(
            carried("SELECT * RENAME (price AS cost), share * 2 AS twice FROM t"),
            of(&[("cost", "money"), ("share", "percent")])
        );
    }

    /// Two columns of one name from the two sides of a join cannot be told
    /// apart in the result, so a computed one takes the format from both.
    #[test]
    fn a_name_two_sides_disagree_on_carries_nothing() {
        assert_eq!(
            carried(
                "SELECT * EXCLUDE (price) FROM t \
                 JOIN (SELECT town, share * 100 AS share FROM t) AS u USING (town)"
            ),
            of(&[])
        );
    }

    #[test]
    fn a_column_is_followed_through_the_steps_before_it() {
        let made = PreviewOp::Statement("SELECT share * 100 AS share, price FROM t".to_owned());
        let read = PreviewOp::Statement("SELECT * FROM a".to_owned());
        assert_eq!(
            chain_of(&[("a", made.clone()), ("b", read)]),
            of(&[("price", "money")])
        );
        assert_eq!(
            chain_of(&[
                ("a", made),
                ("b", PreviewOp::Where("price > 0".to_owned())),
                ("c", PreviewOp::OrderBy("price".to_owned())),
            ]),
            of(&[("price", "money")])
        );
        let model = PreviewOp::Model(
            "-- generated\nCREATE OR REPLACE TABLE \"a\" AS\nSELECT share * 100 AS share FROM t;\n"
                .to_owned(),
        );
        assert_eq!(chain_of(&[("a", model)]), of(&[]));
    }
}

//! Which column each column of a previewed step is taken from, so that what is
//! known about a column of a table (how it is shown) follows the column into a
//! step's result rather than its name.
//!
//! A column is carried only where DuckDB's parse tree shows it taken as it is:
//! a column reference, under its own name or another, or a `*` over relations
//! whose columns are carried. It is read through `WITH`, subqueries, joins,
//! set operations and the steps before it in the chain, and through the column
//! renames a step's model makes after its `CREATE`. A computed column, and
//! a column out of a form this reading does not follow (a table function,
//! `PIVOT`, a `COLUMNS(…)` other than a relation's `*`, a column alias list), is not carried: a column that
//! loses its format shows the stored value, while one that keeps a format it
//! should not shows a wrong one.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::preview::PreviewOp;
use crate::sql_ast::{lex_sql, split_statements, SqlTokenKind};
use crate::sql_gate::serialized_sql;

/// A relation's columns by lowercase name: `Some` for one carried from a
/// source column, `None` for one known to be made some other way, which keeps
/// a same-named source column elsewhere in the relation from being assumed.
type Columns<T> = BTreeMap<String, Option<T>>;

/// A relation's columns in the order it gives them, each with its lowercase
/// name, or `None` for a computed column that has no alias.
type Order<T> = Vec<(Option<String>, Option<T>)>;

/// What is known of a relation: its columns by name, their order when each of
/// them is listed, and whether it may hold columns this reading has not seen.
/// The columns of a source table are known by name alone.
#[derive(Clone)]
struct Relation<T> {
    columns: Columns<T>,
    order: Option<Order<T>>,
    complete: bool,
}

impl<T> Default for Relation<T> {
    fn default() -> Self {
        Self {
            columns: Columns::new(),
            order: None,
            complete: false,
        }
    }
}

/// The tables and `WITH` names a statement can read, by lowercase name.
type Tables<T> = BTreeMap<String, Relation<T>>;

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
    let source = Relation {
        columns: values
            .iter()
            .map(|(name, v)| (name.to_lowercase(), Some(v.clone())))
            .collect(),
        order: None,
        complete: true,
    };
    let mut tables: Tables<T> = BTreeMap::from([(table.to_lowercase(), source)]);
    let mut last = tables
        .get(&root.to_lowercase())
        .cloned()
        .unwrap_or_default();
    let read = |sql: &str, tables: &Tables<T>| -> Option<Relation<T>> {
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
            PreviewOp::Model(text) => model(text, name, &tables, read),
            PreviewOp::Sink { preview_sql, .. } => read(preview_sql, &tables).unwrap_or_default(),
            // It alters tables where they are, and which columns of which
            // are as they were is not read here.
            PreviewOp::Ddl { .. } => {
                tables.clear();
                Relation::default()
            }
            _ => Relation::default(),
        };
        tables.insert(name.to_lowercase(), last.clone());
    }
    last.columns
        .into_iter()
        .filter_map(|(name, v)| Some((name, v?)))
        .collect()
}

/// What arc's model for `step` makes: a `CREATE OR REPLACE TABLE "<step>" AS`
/// over one query, then any `ALTER TABLE .. RENAME COLUMN` of that table, as
/// arc's rename and derive steps are written. A model that holds another kind
/// of statement after the `CREATE`, or lacks the `CREATE`, is not read. The
/// tables it creates ahead of that one, as an unsaved cleaned join does, are
/// read first.
fn model<T: Clone + PartialEq>(
    text: &str,
    step: &str,
    tables: &Tables<T>,
    read: impl Fn(&str, &Tables<T>) -> Option<Relation<T>>,
) -> Relation<T> {
    let table = format!("\"{}\"", step.replace('"', "\"\""));
    let create = format!("CREATE OR REPLACE TABLE {table} AS");
    let mut tables = tables.clone();
    let mut statements = split_statements(text).into_iter().map(|range| &text[range]);
    let mut made = loop {
        let Some(statement) = statements.next() else {
            return Relation::default();
        };
        if let Some(query) = statement.strip_prefix(&create) {
            match read(query, &tables) {
                Some(made) => break made,
                None => return Relation::default(),
            }
        }
        if let Some((name, query)) = statement
            .strip_prefix("CREATE OR REPLACE TABLE \"")
            .and_then(|rest| rest.split_once("\" AS"))
        {
            let relation = read(query, &tables).unwrap_or_default();
            tables.insert(name.replace("\"\"", "\"").to_lowercase(), relation);
        }
    };
    for statement in statements {
        let words: Vec<&str> = lex_sql(statement)
            .into_iter()
            .filter(|t| {
                !matches!(
                    t.kind,
                    SqlTokenKind::LineComment | SqlTokenKind::BlockComment
                )
            })
            .map(|t| &statement[t.span])
            .collect();
        let is = |word: &str, keyword: &str| word.eq_ignore_ascii_case(keyword);
        match words.as_slice() {
            [commit] if is(commit, "COMMIT") => {}
            [alter, table_word, altered, rename, column, from, to_word, to]
                if is(alter, "ALTER")
                    && is(table_word, "TABLE")
                    && is(altered, &table)
                    && is(rename, "RENAME")
                    && is(column, "COLUMN")
                    && is(to_word, "TO") =>
            {
                let (from, to) = (unquoted(from), unquoted(to));
                let source = made.columns.remove(&from).flatten();
                made.columns.insert(to.clone(), source);
                for (name, _) in made.order.iter_mut().flatten() {
                    if name.as_ref() == Some(&from) {
                        *name = Some(to.clone());
                    }
                }
            }
            _ => return Relation::default(),
        }
    }
    made
}

/// The name an identifier stands for, lowercased.
fn unquoted(identifier: &str) -> String {
    identifier
        .strip_prefix('"')
        .and_then(|i| i.strip_suffix('"'))
        .map_or_else(|| identifier.to_owned(), |i| i.replace("\"\"", "\""))
        .to_lowercase()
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
fn query<T: Clone + PartialEq>(node: &Value, tables: &Tables<T>) -> Relation<T> {
    let mut tables = tables.clone();
    for entry in node["cte_map"]["map"].as_array().into_iter().flatten() {
        let Some(name) = entry["key"].as_str() else {
            continue;
        };
        let listed = entry["value"]["aliases"]
            .as_array()
            .is_some_and(|a| !a.is_empty());
        let relation = if listed {
            Relation::default()
        } else {
            query(&entry["value"]["query_node"], &tables)
        };
        tables.insert(name.to_lowercase(), relation);
    }
    match node["type"].as_str() {
        Some("SELECT_NODE") => select(node, &tables),
        Some("SET_OPERATION_NODE") => set_operation(node, &tables),
        _ => Relation::default(),
    }
}

/// The columns of a `UNION`, `INTERSECT` or `EXCEPT`. It puts its sides
/// together by position, and `BY NAME` by name; a column is carried where each
/// side takes it from the same source.
fn set_operation<T: Clone + PartialEq>(node: &Value, tables: &Tables<T>) -> Relation<T> {
    let nodes: Vec<&Value> = node["children"].as_array().into_iter().flatten().collect();
    let children: Vec<Relation<T>> = nodes.iter().map(|child| query(child, tables)).collect();
    let Some((first, rest)) = children.split_first() else {
        return Relation::default();
    };
    let complete = children.iter().all(|child| child.complete);
    if node["setop_type"] == "UNION_BY_NAME" {
        let columns = first
            .columns
            .iter()
            .map(|(name, source)| {
                let agreed = rest
                    .iter()
                    .all(|other| other.columns.get(name) == Some(source));
                (name.clone(), source.clone().filter(|_| agreed))
            })
            .collect();
        return Relation {
            columns,
            order: None,
            complete,
        };
    }
    let orders: Option<Vec<&Order<T>>> = children.iter().map(|c| c.order.as_ref()).collect();
    if let Some(orders) = orders {
        let width = orders[0].len();
        if orders.iter().all(|o| o.len() == width) {
            let mut columns = Columns::new();
            let order: Order<T> = (0..width)
                .map(|at| {
                    let (name, source) = &orders[0][at];
                    let agreed = orders.iter().all(|o| o[at].1 == *source);
                    (name.clone(), source.clone().filter(|_| agreed))
                })
                .collect();
            for (name, source) in &order {
                if let Some(name) = name {
                    add(&mut columns, name.clone(), source.clone());
                }
            }
            return Relation {
                columns,
                order: Some(order),
                complete,
            };
        }
    }
    // Where a side's positions are not known, as under `*` over a source
    // table, sides that choose the same columns in the same way still line up.
    let chosen: Vec<Value> = nodes.iter().map(|child| chosen(child)).collect();
    if chosen.windows(2).all(|pair| pair[0] == pair[1]) {
        return Relation {
            complete,
            ..first.clone()
        };
    }
    Relation::default()
}

/// What of a query node decides which columns it returns, and in what order:
/// not its conditions, nor where in the text it was written.
fn chosen(node: &Value) -> Value {
    fn placeless(value: &Value) -> Value {
        match value {
            Value::Object(map) => Value::Object(
                map.iter()
                    .filter(|(key, _)| *key != "query_location")
                    .map(|(key, v)| (key.clone(), placeless(v)))
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(placeless).collect()),
            other => other.clone(),
        }
    }
    [
        "type",
        "select_list",
        "from_table",
        "cte_map",
        "children",
        "setop_type",
    ]
    .iter()
    .map(|key| placeless(&node[*key]))
    .collect()
}

/// The relations a `FROM` names, each with the name a reference qualifies it
/// by.
fn relations<T: Clone + PartialEq>(
    from: &Value,
    tables: &Tables<T>,
    out: &mut Vec<(String, Relation<T>)>,
) {
    let alias = from["alias"].as_str().filter(|a| !a.is_empty());
    let renamed: Vec<String> = from["column_name_alias"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_lowercase)
        .collect();
    let (name, mut relation) = match from["type"].as_str() {
        Some("JOIN") => {
            relations(&from["left"], tables, out);
            relations(&from["right"], tables, out);
            return;
        }
        Some("BASE_TABLE") => {
            let table = from["table_name"].as_str().unwrap_or("").to_lowercase();
            let relation = tables.get(&table).cloned().unwrap_or_default();
            (alias.map_or(table, str::to_lowercase), relation)
        }
        Some("SUBQUERY") => (
            alias.unwrap_or("").to_lowercase(),
            query(&from["subquery"]["node"], tables),
        ),
        // A table function, a `PIVOT` or a list of values: its columns are
        // not known here.
        _ => (alias.unwrap_or("").to_lowercase(), Relation::default()),
    };
    // An alias list renames by position, which is not followed.
    if !renamed.is_empty() {
        relation = Relation {
            columns: renamed.into_iter().map(|name| (name, None)).collect(),
            ..Relation::default()
        };
    }
    out.push((name, relation));
}

/// The columns a `SELECT` returns, reading `tables`.
fn select<T: Clone + PartialEq>(node: &Value, tables: &Tables<T>) -> Relation<T> {
    let mut from = Vec::new();
    relations(&node["from_table"], tables, &mut from);
    let mut columns = Columns::new();
    let mut order = Some(Order::new());
    // Set once a `*` may have given columns that are not known here.
    let mut unseen = false;
    for item in node["select_list"].as_array().into_iter().flatten() {
        let alias = item["alias"]
            .as_str()
            .filter(|a| !a.is_empty())
            .map(str::to_lowercase);
        match item["class"].as_str() {
            Some("STAR") if alias.is_none() || prefixes(item) => {
                let given = star(item, &from, &mut columns, &mut unseen);
                order = order.zip(given).map(|(mut order, given)| {
                    order.extend(given);
                    order
                });
            }
            Some("COLUMN_REF") => {
                let parts = parts(item);
                let source = referenced(&parts, &from);
                let name = alias.or_else(|| parts.last().cloned());
                if let Some(order) = &mut order {
                    order.push((name.clone(), source.clone()));
                }
                if let Some(name) = name {
                    add(&mut columns, name, source);
                }
            }
            // A computed column with no alias is named by its own text, which
            // no source column is.
            _ => {
                if several(item) {
                    unseen = true;
                    order = None;
                } else if let Some(order) = &mut order {
                    order.push((alias.clone(), None));
                }
                if let Some(name) = alias {
                    add(&mut columns, name, None);
                }
            }
        }
    }
    Relation {
        columns,
        order,
        complete: !unseen,
    }
}

/// Whether an item of a select list may stand for other than one column: it
/// holds a `*` or `COLUMNS(…)`, or unnests a struct.
fn several(item: &Value) -> bool {
    match item {
        Value::Object(map) => {
            item["class"] == "STAR"
                || item["function_name"] == "unnest"
                || map.values().any(several)
        }
        Value::Array(items) => items.iter().any(several),
        _ => false,
    }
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
fn referenced<T: Clone + PartialEq>(parts: &[String], from: &[(String, Relation<T>)]) -> Option<T> {
    let (qualifier, column) = match parts {
        [column] => (None, column),
        [qualifier, column] => (Some(qualifier), column),
        _ => return None,
    };
    let mut found = Columns::new();
    for (name, relation) in from {
        if qualifier.is_some_and(|q| q != name) {
            continue;
        }
        if let Some(source) = relation.columns.get(column) {
            add(&mut found, column.clone(), source.clone());
        }
    }
    found.remove(column).flatten()
}

/// Whether `item` is a `COLUMNS(…) AS 'prefix\0'`, which names each column it
/// stands for by the column's own name after the prefix.
fn prefixes(item: &Value) -> bool {
    item["columns"].as_bool() == Some(true)
        && item["alias"].as_str().is_some_and(|a| a.ends_with("\\0"))
}

/// Add the columns `*` or `relation.*` stands for, after its `EXCLUDE`,
/// `REPLACE` and `RENAME`, and answer their order where it is known.
///
/// Where `unseen` is set, a column not known here may already hold a name, so a
/// column given without a prefix carries nothing.
fn star<T: Clone + PartialEq>(
    item: &Value,
    from: &[(String, Relation<T>)],
    out: &mut Columns<T>,
    unseen: &mut bool,
) -> Option<Order<T>> {
    let relation = item["relation_name"]
        .as_str()
        .filter(|r| !r.is_empty())
        .map(str::to_lowercase);
    // `COLUMNS(relation.*)` stands for what `relation.*` does. A `COLUMNS(…)`
    // that chooses by a pattern or a lambda, or names no relation, is not read.
    if item["columns"].as_bool() == Some(true) && (!item["expr"].is_null() || relation.is_none()) {
        *unseen = true;
        return None;
    }
    let prefix = item["alias"]
        .as_str()
        .filter(|_| prefixes(item))
        .and_then(|a| a.strip_suffix("\\0"))
        .unwrap_or("")
        .to_lowercase();
    let chosen: Vec<&Relation<T>> = from
        .iter()
        .filter(|(name, _)| relation.as_ref().is_none_or(|r| r == name))
        .map(|(_, held)| held)
        .collect();
    let mut columns = Columns::new();
    let mut claimed = *unseen && prefix.is_empty();
    for held in &chosen {
        for (column, source) in &held.columns {
            let source = source.clone().filter(|_| !claimed);
            add(&mut columns, column.clone(), source);
        }
        claimed |= !held.complete && prefix.is_empty();
        *unseen |= !held.complete;
    }
    // A qualifier that names none of them is a struct's field.
    *unseen |= chosen.is_empty();
    // A join by `USING` gives its shared column once, so the order of more
    // than one relation's columns is not put together here.
    let mut order = match chosen.as_slice() {
        [one] => one.order.clone(),
        _ => None,
    };
    let excluded = item["exclude_list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let qualified = item["qualified_exclude_list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["column"].as_str());
    for name in excluded.chain(qualified).map(str::to_lowercase) {
        columns.remove(&name);
        if let Some(order) = &mut order {
            order.retain(|(column, _)| column.as_ref() != Some(&name));
        }
    }
    for replaced in item["replace_list"].as_array().into_iter().flatten() {
        let Some(name) = replaced["key"].as_str().map(str::to_lowercase) else {
            continue;
        };
        let value = &replaced["value"];
        let source = (value["class"] == "COLUMN_REF")
            .then(|| referenced(&parts(value), from))
            .flatten();
        for (column, held) in order.iter_mut().flatten() {
            if column.as_ref() == Some(&name) {
                held.clone_from(&source);
            }
        }
        columns.insert(name, source);
    }
    // `RENAME` names each column as it was before any of them moved.
    let renames: Vec<(String, String)> = item["rename_list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let (old, new) = (r["key"]["column"].as_str()?, r["value"].as_str()?);
            Some((old.to_lowercase(), new.to_lowercase()))
        })
        .collect();
    let moved: Vec<(String, Option<T>)> = renames
        .iter()
        .filter_map(|(old, new)| Some((new.clone(), columns.remove(old)?)))
        .collect();
    for (name, source) in moved {
        add(&mut columns, name, source);
    }
    for (column, _) in order.iter_mut().flatten() {
        let renamed = renames.iter().find(|(old, _)| column.as_ref() == Some(old));
        if let Some((_, new)) = renamed {
            *column = Some(new.clone());
        }
    }
    for (name, source) in columns {
        add(out, format!("{prefix}{name}"), source);
    }
    for (name, held) in order.iter_mut().flatten() {
        if claimed {
            *held = None;
        }
        if let Some(name) = name {
            name.insert_str(0, &prefix);
        }
    }
    order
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

    /// The select list Brightfield writes for a join whose keys share a name.
    #[test]
    fn a_relations_columns_are_followed_under_their_prefix() {
        let joined = "SELECT coalesce(t.share, o.share) AS share, COLUMNS(t.* EXCLUDE (share)), \
                      COLUMNS(o.* EXCLUDE (share)) AS 'o_\\0' \
                      FROM t LEFT JOIN t AS o ON t.share = o.share";
        assert_eq!(
            carried(joined),
            of(&[("o_price", "money"), ("price", "money")])
        );
    }

    #[test]
    fn a_star_after_columns_not_seen_carries_nothing_without_a_prefix() {
        for sql in [
            "SELECT * FROM other, t",
            "SELECT * FROM range(5) AS r(share), t",
            "SELECT * FROM t AS x(price, share), t",
            "SELECT o.*, t.* FROM other AS o, t",
        ] {
            assert_eq!(carried(sql), of(&[]), "{sql}");
        }
        assert_eq!(
            carried("SELECT t.*, COLUMNS(o.*) AS 'o_\\0' FROM t, other AS o"),
            of(&[("price", "money"), ("share", "percent")])
        );
        assert_eq!(
            carried("SELECT o.*, COLUMNS(t.*) AS 't_\\0' FROM other AS o, t"),
            of(&[("t_price", "money"), ("t_share", "percent")])
        );
    }

    #[test]
    fn a_rename_reads_the_names_from_before_it() {
        assert_eq!(
            carried("SELECT * RENAME (share AS price, price AS share) FROM t"),
            of(&[("price", "percent"), ("share", "money")])
        );
        assert_eq!(
            carried("SELECT * RENAME (share AS price, price AS cost) FROM t"),
            of(&[("cost", "money"), ("price", "percent")])
        );
        assert_eq!(carried("SELECT * RENAME (price AS share) FROM t"), of(&[]));
    }

    /// The shape of an unsaved cleaned join: its clean step, then its join.
    #[test]
    fn a_model_reads_the_tables_it_creates_first() {
        let kept = PreviewOp::Model(
            "-- cleaned\nCREATE OR REPLACE TABLE \"l\" AS\nSELECT * FROM t;\n\
             CREATE OR REPLACE TABLE \"s\" AS\nSELECT * FROM l;\n"
                .to_owned(),
        );
        assert_eq!(
            chain_of(&[("s", kept)]),
            of(&[("price", "money"), ("share", "percent")])
        );
    }

    #[test]
    fn a_set_operation_lines_its_sides_up_by_position() {
        for sql in [
            "SELECT share, price FROM t UNION ALL SELECT price, share FROM t",
            "SELECT share, price FROM t EXCEPT SELECT price, share FROM t",
            "SELECT * FROM t UNION ALL SELECT price, share FROM t",
        ] {
            assert_eq!(carried(sql), of(&[]), "{sql}");
        }
        assert_eq!(
            carried("SELECT share AS rate FROM t UNION ALL SELECT share FROM t"),
            of(&[("rate", "percent")])
        );
        assert_eq!(
            carried("SELECT * FROM t UNION ALL SELECT * FROM t WHERE share > 0"),
            of(&[("price", "money"), ("share", "percent")])
        );
        assert_eq!(
            carried("SELECT share, price FROM t UNION BY NAME SELECT price, share FROM t"),
            of(&[("price", "money"), ("share", "percent")])
        );
    }

    /// The text of arc's rename, then of its derive, as it records them.
    #[test]
    fn a_models_renames_are_followed() {
        let renamed = PreviewOp::Model(
            "BEGIN TRANSACTION;\nCREATE OR REPLACE TABLE \"a\" AS\nSELECT *\nFROM t;\n\
             ALTER TABLE \"a\" RENAME COLUMN share TO \"part\";\nCOMMIT;\n"
                .to_owned(),
        );
        assert_eq!(
            chain_of(&[("a", renamed.clone())]),
            of(&[("part", "percent"), ("price", "money")])
        );
        let derived = PreviewOp::Model(
            "BEGIN TRANSACTION;\nCREATE OR REPLACE TABLE \"b\" AS\n\
             SELECT *, part * 100 AS __arc_derived\nFROM a;\n\
             ALTER TABLE \"b\" RENAME COLUMN __arc_derived TO share;\nCOMMIT;\n"
                .to_owned(),
        );
        assert_eq!(
            chain_of(&[("a", renamed), ("b", derived)]),
            of(&[("part", "percent"), ("price", "money")])
        );
        let altered = PreviewOp::Model(
            "CREATE OR REPLACE TABLE \"a\" AS\nSELECT *\nFROM t;\n\
             UPDATE \"a\" SET share = share * 100;\n"
                .to_owned(),
        );
        assert_eq!(chain_of(&[("a", altered)]), of(&[]));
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

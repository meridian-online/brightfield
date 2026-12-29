//! DuckDB parser-backed statement gating, read-only SQL checks, query inspection, and window SQL builders.

use crate::error::{self, EngineError};

/// How many statements DuckDB's own parser reads in `SELECT 1 WHERE
/// <condition>`, or DuckDB's message when it cannot parse it.
///
/// It asks the parser through `duckdb_extract_statements` on a fresh in-memory
/// database, the same probe and the same call `arc` makes before it records a
/// condition. Nothing extracted is prepared, bound or executed, so a condition
/// carrying `CREATE TABLE …` after a `;` is counted here and never run. A fresh
/// database rather than the session's connection, because the rule is `arc`'s
/// and `arc`'s parser has none of the session's extensions loaded.
///
/// A condition holding a NUL byte cannot reach DuckDB's C API at all, and is
/// reported as unparseable in this function's words rather than DuckDB's.
pub fn condition_statement_count(condition: &str) -> Result<usize, String> {
    probe_statement_count(&format!("SELECT 1 WHERE {condition}"), "condition")
}

/// [`condition_statement_count`]'s rule for an order: how many statements
/// DuckDB's parser reads in `SELECT 1 ORDER BY <order>`.
pub fn order_statement_count(order: &str) -> Result<usize, String> {
    probe_statement_count(&format!("SELECT 1 ORDER BY {order}"), "order")
}

/// The statements DuckDB's parser reads in `probe`, which holds `what` — the
/// body both counts above share, so the two refuse by one method.
// The one `unsafe` in the workspace. The `duckdb` crate's own `prepare` calls
// `duckdb_extract_statements` too, and then runs the statements before the last;
// this probe must run none of them, so the C API is called directly. The SAFETY
// comment on the block below gives the contract the call upholds.
#[allow(unsafe_code)]
pub(super) fn probe_statement_count(probe: &str, what: &str) -> Result<usize, String> {
    use duckdb::ffi;
    let Ok(probe) = std::ffi::CString::new(probe) else {
        return Err(format!(
            "the {what} holds a NUL byte, which DuckDB cannot be handed"
        ));
    };
    // SAFETY: `db` and `con` stay null until DuckDB fills them and are checked
    // for success before use; `extracted` is destroyed once
    // `duckdb_extract_statements` has been called, whatever it returned, as
    // DuckDB's API requires;
    // each handle is destroyed exactly once, in reverse order of creation. The
    // error string is copied out before `extracted`, which owns it, is
    // destroyed. The one call made on the connection is
    // `duckdb_extract_statements`, which parses the probe and runs nothing in
    // it; `a_condition_carrying_a_second_statement_is_refused_and_runs_nothing`
    // in `crates/brightfield-engine/tests/rows_under_condition.rs` reads the
    // session's catalog after a refused `CREATE TABLE`.
    unsafe {
        let mut db: ffi::duckdb_database = std::ptr::null_mut();
        if ffi::duckdb_open(std::ptr::null(), &mut db) != ffi::DuckDBSuccess {
            ffi::duckdb_close(&mut db);
            return Err(format!(
                "DuckDB could not open a database to parse the {what} in"
            ));
        }
        let mut con: ffi::duckdb_connection = std::ptr::null_mut();
        if ffi::duckdb_connect(db, &mut con) != ffi::DuckDBSuccess {
            ffi::duckdb_disconnect(&mut con);
            ffi::duckdb_close(&mut db);
            return Err(format!("DuckDB could not connect to parse the {what}"));
        }
        let mut extracted: ffi::duckdb_extracted_statements = std::ptr::null_mut();
        // `0` on a parse error, else the number of statements.
        let count = ffi::duckdb_extract_statements(con, probe.as_ptr(), &mut extracted);
        let outcome = if count == 0 {
            let message = ffi::duckdb_extract_statements_error(extracted);
            Err(if message.is_null() {
                format!("DuckDB could not parse the {what} and gave no reason")
            } else {
                std::ffi::CStr::from_ptr(message)
                    .to_string_lossy()
                    .into_owned()
            })
        } else {
            Ok(count as usize)
        };
        ffi::duckdb_destroy_extracted(&mut extracted);
        ffi::duckdb_disconnect(&mut con);
        ffi::duckdb_close(&mut db);
        outcome
    }
}

/// Whether `sql` is exactly one query that reads rows, or why it is not.
///
/// The gate for SQL the user types. It counts the statements with
/// `probe_statement_count`, which parses the text without executing it.
/// Then it parses the text with `serialized_sql` on a fresh in-memory
/// database, where DuckDB refuses a statement of any kind other than a
/// `SELECT` (a `WITH` or a leading `FROM` parse as one) in its own words. Nothing is bound or run on either path, so a refused
/// `COPY` writes no file and a refused `ATTACH` opens no database, as
/// `refusing_runs_nothing` holds. A file read inside an accepted query is
/// stopped by the preview's locked external access, not by this gate.
///
/// # Errors
///
/// Text starting `it reads as {n} statements, not one` for a count other than
/// one (empty and comment-only text read as 0), else `it is not one query that
/// reads rows: ` and DuckDB's words, which include a syntax error's.
pub fn read_only_statement(sql: &str) -> Result<(), String> {
    let not_a_query = |e: String| format!("it is not one query that reads rows: {e}");
    let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
    // The extraction call reports empty or comment-only text as a failure with
    // no reason, so the parse tree's own statement count settles that case.
    let count = match probe_statement_count(sql, "statement") {
        Ok(count) => count,
        Err(e) => {
            let tree = serialized_sql(&conn, sql).map_err(|_| not_a_query(e))?;
            tree.get("statements")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len)
        }
    };
    if count != 1 {
        return Err(format!("it reads as {count} statements, not one"));
    }
    serialized_sql(&conn, sql).map(|_| ()).map_err(not_a_query)
}

/// The window SQL over `rows_sql` ordered by `ORDER BY ALL`, the one text the
/// reads with no order of their own run.
pub(super) fn unordered_window_sql(rows_sql: &str, offset: u64, limit: u64) -> String {
    format!(
        "SELECT * FROM ({rows_sql}) AS bf_step_rows \
         ORDER BY ALL LIMIT {limit} OFFSET {offset}"
    )
}

/// The window SQL over `rows_sql` in the order `source` holds its rows, for a
/// `source` whose rows come back in the same order when read again: see
/// `Session::set_stored_row_order`.
///
/// The row number is taken inside a CTE that takes `source`'s name, so it is
/// the row's place in the source, before any selection or condition in
/// `rows_sql` runs. A condition that DuckDB answers with a join can hand rows
/// back in another order, and the outer sort puts them right.
pub(super) fn stored_order_window_sql(
    rows_sql: &str,
    source: &str,
    offset: u64,
    limit: u64,
) -> String {
    let source = source.replace('"', "\"\"");
    format!(
        "WITH \"{source}\" AS (SELECT *, row_number() OVER () AS \"{STORED_ROW}\" \
         FROM main.\"{source}\") \
         SELECT * EXCLUDE (\"{STORED_ROW}\") FROM ({rows_sql}) AS bf_step_rows \
         ORDER BY \"{STORED_ROW}\" LIMIT {limit} OFFSET {offset}"
    )
}

/// The column [`stored_order_window_sql`] numbers a source's rows in.
const STORED_ROW: &str = "__bf_stored_row";

/// The window SQL over `rows_sql` ordered by `order`, then by each of its
/// `width` columns by position, so ties between equal keys still fall in one
/// fixed order. The order sits on lines of its own, so a trailing `--` comment
/// in it ends before the tie-break and the `LIMIT` that follow.
pub(super) fn ordered_window_sql(
    rows_sql: &str,
    order: &str,
    width: i64,
    offset: u64,
    limit: u64,
) -> String {
    let ties = (1..=width)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "SELECT * FROM ({rows_sql}) AS bf_step_rows \
         ORDER BY \n{order}\n, {ties} LIMIT {limit} OFFSET {offset}"
    )
}

/// DuckDB's parse tree of `sql`, from `json_serialize_sql` on `conn`, or
/// DuckDB's message when it cannot parse it. The function only parses: nothing
/// in `sql` is bound or run.
pub(super) fn serialized_sql(
    conn: &duckdb::Connection,
    sql: &str,
) -> Result<serde_json::Value, String> {
    let literal = sql.replace('\'', "''");
    let json: String = conn
        .query_row(
            &format!("SELECT json_serialize_sql('{literal}')"),
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let tree: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    if tree.get("error").and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(tree
            .get("error_message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("DuckDB could not parse it")
            .to_string());
    }
    Ok(tree)
}

/// What [`plain_select`] reads in a `SELECT * FROM <table> …` statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlainSelect {
    /// The one table the statement reads, as DuckDB names it.
    pub table: String,
    /// Whether the statement has a `WHERE` clause.
    pub has_where: bool,
    /// The type of each result modifier, in order (`ORDER_MODIFIER`,
    /// `LIMIT_MODIFIER`, `DISTINCT_MODIFIER`, …).
    pub modifiers: Vec<String>,
}

/// Read `sql` with DuckDB's parser as a plain `SELECT * FROM <table>`
/// statement: one statement, a select node rather than a set operation such
/// as `UNION`, no `WITH`, a select list of one bare `*`, a `FROM` of one base
/// table with no alias, sample or time travel, and no `GROUP BY`, `HAVING`,
/// `QUALIFY` or `USING SAMPLE`. It reports the parts left to vary: the table,
/// whether there is a `WHERE`, and the result modifiers.
///
/// It parses on a fresh in-memory database, for the reason
/// [`condition_statement_count`] gives.
///
/// # Errors
///
/// DuckDB's message when it cannot parse `sql`, or the first way the statement
/// departs from that shape.
pub fn plain_select(sql: &str) -> Result<PlainSelect, String> {
    use serde_json::Value;
    let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
    let tree = serialized_sql(&conn, sql)?;
    let statements = tree
        .get("statements")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let [statement] = statements else {
        return Err(format!(
            "it reads as {} statements, not one",
            statements.len()
        ));
    };
    let node = &statement["node"];
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::String(text) => text.is_empty(),
        Value::Bool(b) => !b,
        _ => false,
    };
    if node["type"] != "SELECT_NODE" {
        return Err(format!("it is a {} rather than one SELECT", node["type"]));
    }
    if !empty(&node["cte_map"]["map"]) {
        return Err("it opens with a WITH".to_string());
    }
    let star_is_bare = |star: &Value| {
        star["class"] == "STAR"
            && [
                "relation_name",
                "exclude_list",
                "replace_list",
                "columns",
                "expr",
                "qualified_exclude_list",
                "rename_list",
            ]
            .iter()
            .all(|key| empty(&star[*key]))
    };
    match node["select_list"].as_array().map(Vec::as_slice) {
        Some([star]) if star_is_bare(star) => {}
        _ => return Err("its select list is not one bare `*`".to_string()),
    }
    let from = &node["from_table"];
    let plain_table = from["type"] == "BASE_TABLE"
        && ["alias", "sample", "column_name_alias", "at_clause"]
            .iter()
            .all(|key| empty(&from[*key]));
    let Some(table) = from["table_name"].as_str().filter(|_| plain_table) else {
        return Err("it does not read one plain table".to_string());
    };
    for key in [
        "group_expressions",
        "group_sets",
        "having",
        "sample",
        "qualify",
    ] {
        if !empty(&node[key]) {
            return Err(format!("it has a {key}"));
        }
    }
    if node["aggregate_handling"] != "STANDARD_HANDLING" {
        return Err("it groups its rows".to_string());
    }
    Ok(PlainSelect {
        table: table.to_string(),
        has_where: !node["where_clause"].is_null(),
        modifiers: node["modifiers"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|m| m["type"].as_str().unwrap_or("").to_string())
            .collect(),
    })
}

/// What [`statement_reading`] finds in a statement: the tables it reads and
/// the one column it turns on, if any.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatementReading {
    /// The base tables the statement reads anywhere in its tree, in the order
    /// they appear in the text, without the names its own CTEs bind and without table
    /// functions.
    pub tables: Vec<String>,
    /// The one column the outermost select turns on: the single column of its
    /// `GROUP BY`, else of its windows' `PARTITION BY`, else the single column
    /// its `WHERE` names. `None` for a set operation, or when no one column
    /// qualifies.
    pub name_column: Option<String>,
}

/// Read which tables `sql` reads and which single column it turns on, with
/// DuckDB's parser. Nothing is bound or run.
///
/// A `GROUP BY` or `PARTITION BY` counts when it is exactly one bare column
/// reference, and all of the statement's windows must agree on that column. A
/// `GROUP BY` that is present decides the matter, as do windows when there is
/// no `GROUP BY`; the `WHERE` is asked when neither is present. A `GROUP BY
/// ALL` is a `GROUP BY` that names no one column. The `WHERE`
/// counts the distinct columns named anywhere in its expression, compared
/// without regard to case, so `a > 1 AND b > 2` names two columns
/// and `a > 1 OR a < 0` names `a`. A qualified reference (`t.a`) is the column `a`.
///
/// It parses on a fresh in-memory database, for the reason
/// [`condition_statement_count`] gives.
///
/// # Errors
///
/// DuckDB's message when it cannot parse `sql`, or a note that it is not one
/// statement.
pub fn statement_reading(sql: &str) -> Result<StatementReading, String> {
    use serde_json::Value;
    let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
    let tree = serialized_sql(&conn, sql)?;
    let statements = tree
        .get("statements")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let [statement] = statements else {
        return Err(format!(
            "it reads as {} statements, not one",
            statements.len()
        ));
    };
    let node = &statement["node"];
    let mut bound = Vec::new();
    let mut tables = Vec::new();
    collect_tables(node, &mut bound, &mut tables);
    // The tree's keys do not follow the text, so order by where each table sits.
    tables.sort_by_key(|(at, _)| *at);
    let mut names: Vec<String> = Vec::new();
    for (_, name) in tables {
        if !bound.iter().any(|b| b.eq_ignore_ascii_case(&name)) && !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(StatementReading {
        tables: names,
        name_column: name_column_of(node),
    })
}

/// Push each `BASE_TABLE` name under `node` onto `tables` with its position in
/// the text, and each CTE name onto `bound`.
fn collect_tables(
    node: &serde_json::Value,
    bound: &mut Vec<String>,
    tables: &mut Vec<(u64, String)>,
) {
    use serde_json::Value;
    match node {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("BASE_TABLE") {
                if let Some(name) = map.get("table_name").and_then(Value::as_str) {
                    let at = map
                        .get("query_location")
                        .and_then(Value::as_u64)
                        .unwrap_or(u64::MAX);
                    tables.push((at, name.to_string()));
                }
            }
            if let Some(entries) = map
                .get("cte_map")
                .and_then(|m| m.get("map"))
                .and_then(Value::as_array)
            {
                for entry in entries {
                    if let Some(key) = entry.get("key").and_then(Value::as_str) {
                        bound.push(key.to_string());
                    }
                }
            }
            for value in map.values() {
                collect_tables(value, bound, tables);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_tables(item, bound, tables);
            }
        }
        _ => {}
    }
}

/// The column of a bare `COLUMN_REF`: its last name part.
fn bare_column(expr: &serde_json::Value) -> Option<&str> {
    use serde_json::Value;
    if expr.get("class").and_then(Value::as_str) != Some("COLUMN_REF") {
        return None;
    }
    expr.get("column_names")?.as_array()?.last()?.as_str()
}

/// Push each `WINDOW` node under `node` onto `out`.
fn collect_windows<'a>(node: &'a serde_json::Value, out: &mut Vec<&'a serde_json::Value>) {
    use serde_json::Value;
    match node {
        Value::Object(map) => {
            if map.get("class").and_then(Value::as_str) == Some("WINDOW") {
                out.push(node);
            }
            for value in map.values() {
                collect_windows(value, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_windows(item, out);
            }
        }
        _ => {}
    }
}

/// The rule of [`statement_reading`] for the one column, read off the
/// outermost select.
fn name_column_of(node: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    if node["type"] != "SELECT_NODE" {
        return None;
    }
    let single = |exprs: &[Value]| match exprs {
        [one] => bare_column(one).map(str::to_string),
        _ => None,
    };
    if node["aggregate_handling"] != "STANDARD_HANDLING" {
        // `GROUP BY ALL` leaves its expressions empty and sets this instead.
        return None;
    }
    if let Some(groups) = node["group_expressions"]
        .as_array()
        .filter(|g| !g.is_empty())
    {
        return single(groups);
    }
    let mut windows = Vec::new();
    collect_windows(&node["select_list"], &mut windows);
    collect_windows(&node["qualify"], &mut windows);
    if !windows.is_empty() {
        let mut agreed: Option<String> = None;
        for window in windows {
            let partitions = window["partitions"]
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            let column = single(partitions)?;
            match &agreed {
                Some(seen) if !seen.eq_ignore_ascii_case(&column) => return None,
                Some(_) => {}
                None => agreed = Some(column),
            }
        }
        return agreed;
    }
    let mut refs = Vec::new();
    collect_column_refs(&node["where_clause"], &mut refs);
    let mut distinct: Vec<String> = Vec::new();
    for name in refs {
        if !distinct.iter().any(|d| d.eq_ignore_ascii_case(&name)) {
            distinct.push(name);
        }
    }
    match distinct.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    }
}

/// Whether `condition` holds a star that expands to the columns of a table: a
/// `COLUMNS(*)`, or a subquery's `SELECT *` or bare `FROM t`. A read that adds
/// a column of its own beneath the condition would change what one means. A
/// product and `count(*)` hold none.
///
/// Text with no `*`, `columns`, `from` or `table` in it answers `false`
/// unparsed; any other text DuckDB cannot parse answers `true`.
#[must_use]
pub fn condition_has_star(condition: &str) -> bool {
    fn star(node: &serde_json::Value) -> bool {
        match node {
            serde_json::Value::Object(map) => {
                map.get("class").and_then(serde_json::Value::as_str) == Some("STAR")
                    || map.values().any(star)
            }
            serde_json::Value::Array(items) => items.iter().any(star),
            _ => false,
        }
    }
    // Text with none of these has no star, so most conditions need no parse.
    let lower = condition.to_lowercase();
    if !["*", "columns", "from", "table"]
        .iter()
        .any(|word| lower.contains(word))
    {
        return false;
    }
    duckdb::Connection::open_in_memory()
        .map_err(|e| e.to_string())
        .and_then(|conn| serialized_sql(&conn, &format!("SELECT 1 FROM t WHERE (\n{condition}\n)")))
        .map_or(true, |tree| star(&tree))
}

/// The rule a condition is held to, as the error a read returns.
pub(super) fn gate_condition(condition: &str) -> Result<(), EngineError> {
    let refused = |refusal| EngineError::ConditionRefused {
        condition: condition.to_string(),
        refusal,
    };
    match condition_statement_count(condition) {
        Ok(1) => Ok(()),
        Ok(statements) => Err(refused(error::ConditionRefusal::SecondStatement {
            statements,
        })),
        Err(message) => Err(refused(error::ConditionRefusal::Unparseable { message })),
    }
}

/// [`gate_condition`] for an order.
pub(super) fn gate_order(order: &str) -> Result<(), EngineError> {
    let refused = |refusal| EngineError::OrderRefused {
        order: order.to_string(),
        refusal,
    };
    match order_statement_count(order) {
        Ok(1) => Ok(()),
        Ok(statements) => Err(refused(error::ConditionRefusal::SecondStatement {
            statements,
        })),
        Err(message) => Err(refused(error::ConditionRefusal::Unparseable { message })),
    }
}

/// Push the last `column_names` element of each `COLUMN_REF` node under
/// `node` onto `out`, skipping a name already there.
pub(super) fn collect_column_refs(node: &serde_json::Value, out: &mut Vec<String>) {
    let mut paths = Vec::new();
    collect_column_ref_paths(node, &mut paths);
    for path in paths {
        if let Some(name) = path.into_iter().last() {
            if !out.iter().any(|seen| seen == &name) {
                out.push(name);
            }
        }
    }
}

/// Push the full `column_names` segment path of each `COLUMN_REF` node under
/// `node` onto `out`, skipping a path already there. Preserves struct-field
/// paths such as `["category", "margin"]` and table-qualified references such
/// as `["t", "unit_price"]`.
pub(super) fn collect_column_ref_paths(node: &serde_json::Value, out: &mut Vec<Vec<String>>) {
    match node {
        serde_json::Value::Object(map) => {
            if map.get("class").and_then(serde_json::Value::as_str) == Some("COLUMN_REF") {
                if let Some(names) = map
                    .get("column_names")
                    .and_then(serde_json::Value::as_array)
                {
                    let path: Vec<String> = names
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect();
                    if !path.is_empty() && !out.iter().any(|seen| seen == &path) {
                        out.push(path);
                    }
                }
            }
            for value in map.values() {
                collect_column_ref_paths(value, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_column_ref_paths(item, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{
        plain_select, read_only_statement, serialized_sql, statement_reading, PlainSelect,
        StatementReading,
    };

    fn parse_tree(sql: &str) -> Value {
        let conn = duckdb::Connection::open_in_memory().expect("in-memory DuckDB");
        serialized_sql(&conn, sql).expect("DuckDB parses statement")
    }

    fn span_text<'a>(sql: &'a str, node: &Value) -> &'a str {
        let start = usize::try_from(
            node["query_location"]
                .as_u64()
                .expect("node has u64 query_location"),
        )
        .expect("query_location fits usize");
        let len = usize::try_from(
            node["query_location_length"]
                .as_u64()
                .expect("node has u64 query_location_length"),
        )
        .expect("query_location_length fits usize");
        &sql[start..start + len]
    }

    /// Pin DuckDB 2.0's `json_serialize_sql` node shape for function calls,
    /// binary operators, and constants (`arguments[].expression` rather than
    /// `children`, `literal.{kind,text}` rather than `value`, plus source span
    /// offsets). A DuckDB upgrade that reshapes expression nodes fails here.
    #[test]
    fn parse_tree_pins_function_and_constant_shapes() {
        let sql = "SELECT round(median_income * 10000, 2) AS income_usd, \
                   42, 3.14, 'inland', TRUE, NULL FROM california_housing";
        let tree = parse_tree(sql);
        let statements = tree["statements"].as_array().expect("statements array");
        assert_eq!(statements.len(), 1);
        let node = &statements[0]["node"];
        assert_eq!(node["type"], "SELECT_NODE");

        let select_list = node["select_list"].as_array().expect("select_list array");
        assert_eq!(select_list.len(), 6);

        // Nested function call with an arithmetic operator and constants.
        let round_fn = &select_list[0];
        assert_eq!(round_fn["class"], "FUNCTION");
        assert_eq!(round_fn["type"], "FUNCTION");
        assert_eq!(round_fn["function_name"], "round");
        assert_eq!(round_fn["is_operator"], false);
        assert_eq!(round_fn["alias"], "income_usd");
        assert_eq!(span_text(sql, round_fn), "round(median_income * 10000, 2)");
        assert!(
            round_fn.get("children").is_none(),
            "DuckDB 2.0 uses `arguments`, not legacy `children`"
        );
        let round_args = round_fn["arguments"].as_array().expect("arguments array");
        assert_eq!(round_args.len(), 2);

        let mul_fn = &round_args[0]["expression"];
        assert_eq!(mul_fn["class"], "FUNCTION");
        assert_eq!(mul_fn["type"], "FUNCTION");
        assert_eq!(mul_fn["function_name"], "*");
        assert_eq!(mul_fn["is_operator"], true);
        assert_eq!(span_text(sql, mul_fn), "median_income * 10000");
        let mul_args = mul_fn["arguments"].as_array().expect("mul arguments array");
        assert_eq!(mul_args.len(), 2);

        let col = &mul_args[0]["expression"];
        assert_eq!(col["class"], "COLUMN_REF");
        assert_eq!(col["column_names"], serde_json::json!(["median_income"]));
        assert_eq!(span_text(sql, col), "median_income");

        let scale = &mul_args[1]["expression"];
        assert_eq!(scale["class"], "CONSTANT");
        assert_eq!(scale["type"], "VALUE_CONSTANT");
        assert_eq!(scale["literal"]["kind"], "INTEGER");
        assert_eq!(scale["literal"]["text"], "10000");
        assert_eq!(span_text(sql, scale), "10000");

        let precision = &round_args[1]["expression"];
        assert_eq!(precision["class"], "CONSTANT");
        assert_eq!(precision["literal"]["kind"], "INTEGER");
        assert_eq!(precision["literal"]["text"], "2");

        // Constant node shapes across literal kinds.
        let expected_constants = [
            (1, "INTEGER", "42", "42"),
            (2, "NUMERIC", "3.14", "3.14"),
            (3, "STRING", "inland", "'inland'"),
            (4, "BOOLEAN", "true", "TRUE"),
            (5, "NULL_LITERAL", "", "NULL"),
        ];
        for (idx, kind, text, span) in expected_constants {
            let constant = &select_list[idx];
            assert_eq!(constant["class"], "CONSTANT", "index {idx}");
            assert_eq!(constant["type"], "VALUE_CONSTANT", "index {idx}");
            assert!(
                constant.get("value").is_none(),
                "DuckDB 2.0 uses `literal`, not legacy `value` (index {idx})"
            );
            assert_eq!(constant["literal"]["kind"], kind, "index {idx}");
            assert_eq!(constant["literal"]["text"], text, "index {idx}");
            assert_eq!(span_text(sql, constant), span, "index {idx}");
        }
    }

    /// Pin DuckDB 2.0's `json_serialize_sql` node shape for chained CTEs,
    /// window expressions, comparisons, and subqueries.
    #[test]
    fn parse_tree_pins_cte_window_and_subquery_shapes() {
        let sql = "WITH old_blocks AS (\
                       SELECT * FROM california_housing WHERE house_age > 10\
                   ), \
                   by_band AS (\
                       SELECT round(latitude) AS band, count(*) AS blocks, \
                              avg(median_income) AS income \
                       FROM old_blocks GROUP BY ALL\
                   ) \
                   SELECT by_band.band, \
                          sum(by_band.income * 10000) OVER (PARTITION BY by_band.band ORDER BY by_band.blocks) AS band_sum \
                   FROM by_band \
                   JOIN (SELECT * FROM regions) AS r ON by_band.band = r.band \
                   WHERE by_band.blocks > 100 \
                   ORDER BY by_band.band";
        let tree = parse_tree(sql);
        let statements = tree["statements"].as_array().expect("statements array");
        assert_eq!(statements.len(), 1);
        let outer = &statements[0]["node"];
        assert_eq!(outer["type"], "SELECT_NODE");

        // Chained CTEs in `cte_map.map`.
        let ctes = outer["cte_map"]["map"].as_array().expect("cte_map.map");
        assert_eq!(ctes.len(), 2);
        assert_eq!(ctes[0]["key"], "old_blocks");
        assert_eq!(ctes[1]["key"], "by_band");

        let old_blocks = &ctes[0]["value"]["query_node"];
        assert_eq!(old_blocks["type"], "SELECT_NODE");
        assert_eq!(old_blocks["from_table"]["type"], "BASE_TABLE");
        assert_eq!(old_blocks["from_table"]["table_name"], "california_housing");
        assert_eq!(
            span_text(sql, &old_blocks["from_table"]),
            "california_housing"
        );
        assert_eq!(old_blocks["where_clause"]["class"], "COMPARISON");
        assert_eq!(old_blocks["where_clause"]["left"]["class"], "COLUMN_REF");
        assert_eq!(
            old_blocks["where_clause"]["left"]["column_names"],
            serde_json::json!(["house_age"])
        );
        assert_eq!(old_blocks["where_clause"]["right"]["class"], "CONSTANT");
        assert_eq!(
            old_blocks["where_clause"]["right"]["literal"],
            serde_json::json!({ "kind": "INTEGER", "text": "10" })
        );

        let by_band = &ctes[1]["value"]["query_node"];
        assert_eq!(by_band["type"], "SELECT_NODE");
        assert_eq!(by_band["from_table"]["type"], "BASE_TABLE");
        assert_eq!(by_band["from_table"]["table_name"], "old_blocks");
        assert_ne!(by_band["aggregate_handling"], "STANDARD_HANDLING");
        let by_band_select = by_band["select_list"]
            .as_array()
            .expect("by_band select_list");
        assert_eq!(by_band_select[0]["class"], "FUNCTION");
        assert_eq!(by_band_select[0]["function_name"], "round");
        assert_eq!(by_band_select[0]["alias"], "band");
        assert_eq!(
            by_band_select[0]["arguments"]
                .as_array()
                .expect("round arguments")
                .len(),
            1
        );

        // Window expression over an arithmetic function call.
        let outer_select = outer["select_list"].as_array().expect("outer select_list");
        let window = &outer_select[1];
        assert_eq!(window["class"], "WINDOW");
        assert_eq!(window["function_name"], "sum");
        assert_eq!(window["alias"], "band_sum");
        assert_eq!(
            window["partitions"][0]["column_names"],
            serde_json::json!(["by_band", "band"])
        );
        assert_eq!(
            window["orders"][0]["expression"]["column_names"],
            serde_json::json!(["by_band", "blocks"])
        );
        let window_arg = &window["arguments"][0]["expression"];
        assert_eq!(window_arg["class"], "FUNCTION");
        assert_eq!(window_arg["function_name"], "*");
        assert_eq!(window_arg["is_operator"], true);

        // Joined subquery node shape.
        assert_eq!(outer["from_table"]["type"], "JOIN");
        let right = &outer["from_table"]["right"];
        assert_eq!(right["type"], "SUBQUERY");
        assert_eq!(right["alias"], "r");
        assert_eq!(right["subquery"]["node"]["type"], "SELECT_NODE");
        assert_eq!(
            right["subquery"]["node"]["from_table"]["table_name"],
            "regions"
        );
    }

    #[test]
    fn statement_reading_handles_function_calls_constants_and_ctes() {
        // Chained CTEs with nested function calls and constants in select list and WHERE.
        let reading = statement_reading(
            "WITH filtered AS (SELECT * FROM california_housing WHERE house_age > 10), \
             scored AS (SELECT round(median_income * 10000) AS income_usd, \
                               coalesce(ocean_proximity, 'unknown') AS prox \
                        FROM filtered WHERE abs(house_age - 20) < 5) \
             SELECT income_usd, prox FROM scored WHERE lower(trim(prox)) = 'inland'",
        )
        .expect("chained CTEs with functions parse");
        assert_eq!(
            reading,
            StatementReading {
                tables: vec!["california_housing".to_string()],
                name_column: Some("prox".to_string()),
            }
        );

        // CTE joined with a second base table and a window function wrapping an expression.
        let reading = statement_reading(
            "WITH filtered AS (SELECT * FROM california_housing WHERE house_age > 10) \
             SELECT round(median_income * 10000) AS income_usd, \
                    sum(population * 2) OVER (PARTITION BY house_age ORDER BY latitude) \
             FROM filtered JOIN regions ON filtered.region_id = regions.id",
        )
        .expect("CTE join with window expression parses");
        assert_eq!(
            reading,
            StatementReading {
                tables: vec!["california_housing".to_string(), "regions".to_string()],
                name_column: Some("house_age".to_string()),
            }
        );

        // GROUP BY a bare column vs GROUP BY a function expression.
        let bare_group = statement_reading(
            "SELECT house_age, round(avg(median_income * 10000), 2) \
             FROM california_housing GROUP BY house_age",
        )
        .expect("bare group by parses");
        assert_eq!(bare_group.tables, vec!["california_housing".to_string()]);
        assert_eq!(bare_group.name_column.as_deref(), Some("house_age"));

        let expr_group = statement_reading(
            "SELECT round(latitude) AS band, avg(median_income) \
             FROM california_housing GROUP BY round(latitude)",
        )
        .expect("expression group by parses");
        assert_eq!(expr_group.tables, vec!["california_housing".to_string()]);
        assert_eq!(expr_group.name_column, None);

        // String constant with an escaped single quote exercises `serialized_sql` quoting.
        let quoted_const = statement_reading("SELECT * FROM notes WHERE body = 'it''s fine'")
            .expect("escaped string constant parses");
        assert_eq!(
            quoted_const,
            StatementReading {
                tables: vec!["notes".to_string()],
                name_column: Some("body".to_string()),
            }
        );
    }

    #[test]
    fn read_only_statement_and_plain_select_handle_expressions_and_ctes() {
        let cte_with_expressions = "WITH old_blocks AS (\
                SELECT * FROM california_housing WHERE house_age > 10\
            ) \
            SELECT round(median_income * 10000) AS income_usd, 'it''s ok' AS tag \
            FROM old_blocks WHERE abs(house_age - 20) < 5";
        assert_eq!(read_only_statement(cte_with_expressions), Ok(()));

        let plain = plain_select(
            "SELECT * FROM california_housing \
             WHERE round(median_income * 10000) > 30000 AND ocean_proximity = 'INLAND' \
             ORDER BY house_age LIMIT 25",
        )
        .expect("plain SELECT * with expression WHERE parses");
        assert_eq!(
            plain,
            PlainSelect {
                table: "california_housing".to_string(),
                has_where: true,
                modifiers: vec!["ORDER_MODIFIER".to_string(), "LIMIT_MODIFIER".to_string()],
            }
        );

        assert_eq!(
            plain_select(cte_with_expressions).unwrap_err(),
            "it opens with a WITH"
        );
        for sql in [
            "SELECT round(median_income * 10000) FROM california_housing",
            "SELECT 1 FROM california_housing",
            "SELECT * EXCLUDE (house_age) FROM california_housing",
        ] {
            assert_eq!(
                plain_select(sql).unwrap_err(),
                "its select list is not one bare `*`",
                "{sql}"
            );
        }
    }
}

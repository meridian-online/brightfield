//! Read-only DuckDB measurement for SQL CTE nodes: exact schema from
//! `DESCRIBE` and estimated row count from `EXPLAIN (FORMAT JSON)`.
//!
//! Each top-level CTE declared in a relation-producing SQL statement is probed
//! by keeping its declaring statement's `WITH` prefix up through that CTE and
//! selecting `SELECT * FROM "<cte>"`. Both `DESCRIBE` and `EXPLAIN` plan that
//! rewritten query without executing the CTE body and without ever injecting
//! `AS MATERIALIZED`.
//!
//! **Honesty ladder:** a CTE whose upstream table or file is missing, or whose
//! body fails to parse or bind, produces no measurement rather than fabricating
//! columns or row counts. Any row count from `EXPLAIN` is always represented as
//! [`CteMeasurement::estimated_rows`], distinct from an exact materialised
//! `row_count`, and formatted with an explicit estimate marker (`~N rows (est.)`).

use std::collections::BTreeMap;
use std::path::Path;

use duckdb::{AccessMode, Config, Connection};
use serde_json::Value;

use crate::cte::cte_id;
use crate::graph::{AssetId, StepId};
use crate::sql_assets::{extract_statement_assets, CteBody, StatementAssets};

/// One column of a CTE's `DESCRIBE` schema.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CteColumn {
    /// Column name reported by DuckDB `DESCRIBE`.
    pub name: String,
    /// Column SQL type reported by DuckDB `DESCRIBE` (for example `BIGINT`, `VARCHAR`).
    pub data_type: String,
}

/// Measured metadata for one CTE node, obtained from DuckDB without running
/// the CTE or forcing `AS MATERIALIZED`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash)]
pub struct CteMeasurement {
    /// Columns reported by `DESCRIBE` on the `WITH`-prefix rewritten query.
    pub columns: Vec<CteColumn>,
    /// Estimated row count reported by `EXPLAIN (FORMAT JSON)` on the
    /// `WITH`-prefix rewritten query. Always an estimate, never an exact
    /// materialised count.
    pub estimated_rows: Option<u64>,
}

impl CteMeasurement {
    /// `true` when neither schema columns nor an estimated row count were
    /// measured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.columns.is_empty() && self.estimated_rows.is_none()
    }

    /// Compact schema chip label for a CTE card on the canvas (`1 col`, `3 cols`),
    /// or `None` when `DESCRIBE` returned no columns.
    #[must_use]
    pub fn schema_chip_label(&self) -> Option<String> {
        match self.columns.len() {
            0 => None,
            1 => Some("1 col".to_string()),
            n => Some(format!("{n} cols")),
        }
    }

    /// Estimated row-count readout for a CTE card on the canvas
    /// (`~1 row (est.)`, `~1,234 rows (est.)`), or `None` when `EXPLAIN`
    /// produced no estimate.
    #[must_use]
    pub fn estimated_rows_label(&self) -> Option<String> {
        self.estimated_rows.map(format_estimated_rows)
    }
}

/// Format an `EXPLAIN` row estimate with thousands separators and an explicit
/// estimate marker (`~N rows (est.)`), keeping it distinct from an exact
/// materialised count (`formatting_labels_distinguish_estimates_and_singular_plural`).
#[must_use]
pub fn format_estimated_rows(rows: u64) -> String {
    let grouped = group_digits(rows);
    if rows == 1 {
        format!("~{grouped} row (est.)")
    } else {
        format!("~{grouped} rows (est.)")
    }
}

/// Format an integer with comma thousands separators.
#[must_use]
pub(crate) fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(ch);
    }
    formatted
}

/// A rewritten `WITH`-prefix probe query for one top-level CTE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CteProbe {
    /// Node id matching [`cte_id`] (`cte.<protocol>.<relation>#<name>`).
    pub node_id: AssetId,
    /// Owning step name.
    pub step_id: StepId,
    /// Relation produced by the declaring statement.
    pub relation: String,
    /// Lowercased CTE name.
    pub cte_name: String,
    /// Rewritten `WITH [RECURSIVE] ... SELECT * FROM "<name>"` query. Never
    /// injects `AS MATERIALIZED`.
    pub query: String,
}

fn quote_duckdb_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn quote_duckdb_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Build deterministic `WITH`-prefix probe queries for parsed top-level CTEs
/// declared by relation-producing statements in `sql_by_step`.
///
/// Uses [`extract_statement_assets`] statement/CTE slices like
/// [`crate::explode_ctes`] so each [`CteProbe::node_id`] matches its canvas
/// node id (`cte_probes_preserve_declaration_order_and_never_inject_materialized`).
/// Malformed (`CteBody::Opaque`) CTEs are skipped.
#[must_use]
pub fn cte_probes(protocol: &str, sql_by_step: &BTreeMap<StepId, String>) -> Vec<CteProbe> {
    let mut probes = Vec::new();
    for (step_id, sql) in sql_by_step {
        for statement in extract_statement_assets(sql) {
            let StatementAssets::Parsed {
                produced: Some(relation),
                ctes,
                range: (stmt_start, stmt_end),
                ..
            } = statement
            else {
                continue;
            };
            if ctes.is_empty() {
                continue;
            }
            let Some(stmt_text) = sql.get(stmt_start..stmt_end) else {
                continue;
            };
            let mut prefix_decls: Vec<&str> = Vec::with_capacity(ctes.len());
            for cte in &ctes {
                if !matches!(cte.body, CteBody::Parsed(_)) {
                    continue;
                }
                let Some(decl) = stmt_text.get(cte.range.0..cte.range.1) else {
                    continue;
                };
                prefix_decls.push(decl);
                let with_kw = if cte.recursive {
                    "WITH RECURSIVE "
                } else {
                    "WITH "
                };
                let query = format!(
                    "{with_kw}{} SELECT * FROM {}",
                    prefix_decls.join(", "),
                    quote_duckdb_ident(&cte.name),
                );
                probes.push(CteProbe {
                    node_id: cte_id(protocol, &relation, &cte.name),
                    step_id: step_id.clone(),
                    relation: relation.clone(),
                    cte_name: cte.name.clone(),
                    query,
                });
            }
        }
    }
    probes
}

/// Parse the root estimated cardinality from one `EXPLAIN (FORMAT JSON)`
/// `explain_value` payload.
fn parse_explain_json_cardinality(json_text: &str) -> Option<u64> {
    let value: Value = serde_json::from_str(json_text).ok()?;
    let root = match &value {
        Value::Array(items) => items.first()?,
        Value::Object(_) => &value,
        _ => return None,
    };
    if let Some(est) = root
        .get("extra_info")
        .and_then(|info| info.get("Estimated Cardinality"))
    {
        if let Some(n) = est.as_u64() {
            return Some(n);
        }
        if let Some(s) = est.as_str() {
            if let Ok(n) = s.trim().parse::<u64>() {
                return Some(n);
            }
        }
    }
    if root.get("name").and_then(Value::as_str) == Some("EMPTY_RESULT") {
        return Some(0);
    }
    None
}

fn describe_probe(conn: &Connection, query: &str) -> Option<Vec<CteColumn>> {
    let sql = format!("DESCRIBE {query}");
    let mut stmt = conn.prepare(&sql).ok()?;
    let mut rows = stmt.query([]).ok()?;
    let mut columns = Vec::new();
    while let Ok(Some(row)) = rows.next() {
        let name: String = row.get(0).ok()?;
        let data_type: String = row.get(1).ok()?;
        columns.push(CteColumn { name, data_type });
    }
    Some(columns)
}

fn explain_probe_estimated_rows(conn: &Connection, query: &str) -> Option<u64> {
    let sql = format!("EXPLAIN (FORMAT JSON) {query}");
    let mut stmt = conn.prepare(&sql).ok()?;
    let mut rows = stmt.query([]).ok()?;
    let mut physical: Option<u64> = None;
    let mut logical_opt: Option<u64> = None;
    let mut fallback: Option<u64> = None;
    while let Ok(Some(row)) = rows.next() {
        let key: String = row.get(0).unwrap_or_default();
        let val: String = match row.get(1) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let Some(est) = parse_explain_json_cardinality(&val) else {
            continue;
        };
        match key.as_str() {
            "physical_plan" => physical = Some(est),
            "logical_opt" => logical_opt = Some(est),
            _ if fallback.is_none() => fallback = Some(est),
            _ => {}
        }
    }
    physical.or(logical_opt).or(fallback)
}

/// Measure resolvable CTEs in `sql_by_step` against an already-open DuckDB
/// `conn` using read-only `DESCRIBE` and `EXPLAIN (FORMAT JSON)`.
///
/// CTEs whose upstream relations or files are absent fail to bind and are
/// omitted from the returned map rather than returning empty or fabricated
/// entries. Deterministic (`BTreeMap` keyed by `AssetId`).
#[must_use]
pub fn measure_ctes_on_connection(
    conn: &Connection,
    protocol: &str,
    sql_by_step: &BTreeMap<StepId, String>,
) -> BTreeMap<AssetId, CteMeasurement> {
    let mut out = BTreeMap::new();
    for probe in cte_probes(protocol, sql_by_step) {
        let Some(columns) = describe_probe(conn, &probe.query) else {
            continue;
        };
        let estimated_rows = explain_probe_estimated_rows(conn, &probe.query);
        let measurement = CteMeasurement {
            columns,
            estimated_rows,
        };
        if !measurement.is_empty() {
            out.entry(probe.node_id).or_insert(measurement);
        }
    }
    out
}

/// Open `db_path` in strictly read-only mode, optionally set DuckDB's
/// `file_search_path` to `protocol_dir` so relative file readers inside CTEs
/// bind against the Protocol folder, and measure resolvable CTEs in
/// `sql_by_step`.
///
/// # Errors
/// Returns an error string when `db_path` cannot be opened read-only.
pub fn measure_ctes_in_db(
    db_path: &Path,
    protocol_dir: Option<&Path>,
    protocol: &str,
    sql_by_step: &BTreeMap<StepId, String>,
) -> Result<BTreeMap<AssetId, CteMeasurement>, String> {
    if sql_by_step.is_empty() {
        return Ok(BTreeMap::new());
    }
    let config = Config::default()
        .access_mode(AccessMode::ReadOnly)
        .map_err(|e| format!("failed to configure read-only DuckDB access: {e}"))?;
    let conn = Connection::open_with_flags(db_path, config)
        .map_err(|e| format!("failed to open {} read-only: {e}", db_path.display()))?;
    if let Some(dir) = protocol_dir {
        let sql = format!(
            "SET file_search_path = {}",
            quote_duckdb_string(&dir.to_string_lossy()),
        );
        let _ = conn.execute_batch(&sql);
    }
    Ok(measure_ctes_on_connection(&conn, protocol, sql_by_step))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cte_probes_preserve_declaration_order_and_never_inject_materialized() {
        let mut sql_by_step = BTreeMap::new();
        sql_by_step.insert(
            "summary".to_string(),
            "CREATE OR REPLACE TABLE summary AS \
             WITH filtered AS (SELECT id, amount FROM raw_orders WHERE amount > 10), \
                  rollup AS (SELECT count(*) AS n, sum(amount) AS total FROM filtered) \
             SELECT * FROM rollup;"
                .to_string(),
        );
        let probes = cte_probes("orders", &sql_by_step);
        assert_eq!(probes.len(), 2);
        assert_eq!(probes[0].node_id, "cte.orders.summary#filtered");
        assert_eq!(probes[1].node_id, "cte.orders.summary#rollup");
        assert!(probes[0].query.starts_with("WITH filtered AS ("));
        assert!(probes[0].query.ends_with("SELECT * FROM \"filtered\""));
        assert!(probes[1].query.contains("filtered AS ("));
        assert!(probes[1].query.contains("rollup AS ("));
        assert!(probes[1].query.ends_with("SELECT * FROM \"rollup\""));
        for probe in &probes {
            assert!(
                !probe.query.to_ascii_uppercase().contains("MATERIALIZED"),
                "probe must never inject AS MATERIALIZED: {}",
                probe.query
            );
        }
    }

    #[test]
    fn parse_explain_json_reads_string_and_number_and_empty_result() {
        let str_json =
            r#"[{"name":"PROJECTION","children":[],"extra_info":{"Estimated Cardinality":"42"}}]"#;
        assert_eq!(parse_explain_json_cardinality(str_json), Some(42));

        let num_json =
            r#"[{"name":"PROJECTION","children":[],"extra_info":{"Estimated Cardinality":7}}]"#;
        assert_eq!(parse_explain_json_cardinality(num_json), Some(7));

        let empty_json = r#"[{"name":"EMPTY_RESULT","children":[],"extra_info":{}}]"#;
        assert_eq!(parse_explain_json_cardinality(empty_json), Some(0));

        let missing_json = r#"[{"name":"CTE","children":[],"extra_info":{"CTE Name":"a"}}]"#;
        assert_eq!(parse_explain_json_cardinality(missing_json), None);
    }

    #[test]
    fn formatting_labels_distinguish_estimates_and_singular_plural() {
        assert_eq!(format_estimated_rows(0), "~0 rows (est.)");
        assert_eq!(format_estimated_rows(1), "~1 row (est.)");
        assert_eq!(format_estimated_rows(12345), "~12,345 rows (est.)");

        let one = CteMeasurement {
            columns: vec![CteColumn {
                name: "id".to_string(),
                data_type: "BIGINT".to_string(),
            }],
            estimated_rows: Some(1),
        };
        assert_eq!(one.schema_chip_label().as_deref(), Some("1 col"));
        assert_eq!(one.estimated_rows_label().as_deref(), Some("~1 row (est.)"));

        let empty = CteMeasurement::default();
        assert!(empty.is_empty());
        assert_eq!(empty.schema_chip_label(), None);
        assert_eq!(empty.estimated_rows_label(), None);
    }
}

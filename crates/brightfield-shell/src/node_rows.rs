//! The rows of any node of a Protocol, read from the Protocol's last run.
//!
//! A run leaves each step's table in the Protocol's database. This reads the
//! tables a node's spec names out of it as Parquet snapshots, the form
//! [`crate::protocol_panels::with_protocol_tables`] points a spec's `data:` at.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::protocol_panels::{
    parquet_name, raw_load_tables, shipped_database, snapshot_tables,
    snapshot_tables_excluding_lineage, with_protocol_tables,
};

/// What the last run holds for the tables a node reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeRows {
    /// Every table is snapshotted: each name as the spec writes it, with the
    /// Parquet file holding its rows. `sample` is set when the rows come from
    /// a sampled run, not the whole one.
    Ready {
        tables: Vec<(String, PathBuf)>,
        sample: bool,
    },
    /// At least one table has no rows to read, so the node has to be run
    /// first. `tables` names each one that is missing. `reasons` says why for
    /// those the database holds but could not be copied; a table the database
    /// simply lacks has no entry.
    NotReached {
        tables: Vec<String>,
        reasons: BTreeMap<String, String>,
    },
}

/// How the name of the temporary folder a hand-written Protocol's table is
/// copied to starts.
pub(crate) const RUN_TABLE_FOLDER: &str = "brightfield-run-table-";
/// How the name of the temporary folder ran steps' tables are copied to starts.
pub(crate) const TABLE_SESSIONS_FOLDER: &str = "brightfield-table-sessions-";
/// How the name of the temporary folder the tables of a Protocol's saved charts
/// are copied to starts.
pub(crate) const PROTOCOL_TABLES_FOLDER: &str = "brightfield-protocol-tables-";

/// Whether `file` is a copy Brightfield took of a table in a run's database:
/// one in a Protocol's `.grid/` folder, or in a temporary folder whose name
/// starts as one of the three above does.
#[must_use]
pub fn is_run_copy(file: &Path) -> bool {
    file.parent().is_some_and(|folder| {
        folder.components().any(|part| {
            let name = part.as_os_str().to_string_lossy();
            name == crate::model_inspector::GRID_DIR
                || [
                    RUN_TABLE_FOLDER,
                    TABLE_SESSIONS_FOLDER,
                    PROTOCOL_TABLES_FOLDER,
                ]
                .iter()
                .any(|start| name.starts_with(start))
        })
    })
}

/// Snapshot each of `tables` the Protocol in `dir` holds rows for, as
/// `<into>/<name in lower case>.parquet`. A Protocol with no database, a table
/// the database lacks, or one that cannot be copied makes the whole answer
/// [`NodeRows::NotReached`]. With `confined`, DuckDB may touch the database
/// and `into` alone.
///
/// A manifest that does not load reads as a Protocol with no database, so the
/// answer is [`NodeRows::NotReached`]: the caller runs the Protocol next, and
/// the run reports the manifest's real error.
///
/// # Errors
///
/// The database exists but could not be opened or read.
pub fn rows_from_run(
    dir: &Path,
    tables: &[String],
    into: &Path,
    confined: bool,
) -> Result<NodeRows, String> {
    rows_from_run_with(dir, tables, into, confined, false)
}

/// As [`rows_from_run`], keeping columns verbatim (including internal staging
/// lineage columns) for saved charts and dashboards whose specs may reference
/// them directly (`derived_step_snapshots_omit_internal_lineage_while_quarantine_and_raw_keep_them`).
///
/// # Errors
///
/// As [`rows_from_run`].
pub fn rows_from_run_verbatim(
    dir: &Path,
    tables: &[String],
    into: &Path,
    confined: bool,
) -> Result<NodeRows, String> {
    rows_from_run_with(dir, tables, into, confined, true)
}

fn rows_from_run_with(
    dir: &Path,
    tables: &[String],
    into: &Path,
    confined: bool,
    verbatim: bool,
) -> Result<NodeRows, String> {
    let not_reached = |reasons| NodeRows::NotReached {
        tables: tables.to_vec(),
        reasons,
    };
    let Some(db) = arc::spec::Manifest::load(dir)
        .ok()
        .and_then(|manifest| run_database(dir, &manifest))
    else {
        return Ok(not_reached(BTreeMap::new()));
    };
    let wanted: BTreeSet<String> = tables.iter().cloned().collect();
    let failed = if verbatim {
        snapshot_tables(&db, &wanted, into, confined)
    } else {
        let raw_tables = raw_load_tables(dir);
        snapshot_tables_excluding_lineage(&db, &wanted, into, confined, &raw_tables)
    }
    .map_err(|problem| problem.message())?;

    let mut missing = Vec::new();
    let mut reasons = BTreeMap::new();
    let mut ready = Vec::new();
    for table in tables {
        let lower = table.to_lowercase();
        let file = into.join(parquet_name(&lower));
        if let Some(reason) = failed.get(&lower) {
            missing.push(table.clone());
            reasons.insert(table.clone(), reason.clone());
        } else if file.is_file() {
            ready.push((table.clone(), file));
        } else {
            missing.push(table.clone());
        }
    }
    if missing.is_empty() {
        Ok(NodeRows::Ready {
            tables: ready,
            sample: false,
        })
    } else {
        Ok(NodeRows::NotReached {
            tables: missing,
            reasons,
        })
    }
}

/// The database a run of the Protocol in `dir` left, when it is there: the one
/// its manifest's `db:` names inside the folder, or, for a manifest that names
/// none, the working database arc keeps for the folder.
pub(crate) fn run_database(dir: &Path, manifest: &arc::spec::Manifest) -> Option<PathBuf> {
    if manifest.db.is_some() {
        return shipped_database(dir, manifest);
    }
    manifest.db_path(dir).ok().filter(|db| db.is_file())
}

/// `spec` with a `data:` entry for each snapshot in `rows`, so it loads them.
/// Rows not reached add nothing: the spec comes back as it was.
///
/// # Errors
///
/// The spec is not a YAML mapping.
pub fn inject(spec: &str, rows: &NodeRows) -> Result<String, String> {
    let NodeRows::Ready { tables, .. } = rows else {
        return Ok(spec.to_string());
    };
    let Some((_, file)) = tables.first() else {
        return Ok(spec.to_string());
    };
    let dir = file.parent().unwrap_or_else(|| Path::new(""));
    with_protocol_tables(spec, dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Protocol folder whose manifest names `local.duckdb`, holding the
    /// tables made by `sql` (none when `sql` is empty and `made` is false).
    fn protocol(sql: Option<&str>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = String::from("name: fixture\n");
        if let Some(sql) = sql {
            manifest.push_str("db: local.duckdb\n");
            let conn = duckdb::Connection::open(dir.path().join("local.duckdb")).unwrap();
            conn.execute_batch(sql).unwrap();
        }
        std::fs::write(dir.path().join("arcform.yaml"), manifest).unwrap();
        dir
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn a_run_table_is_snapshotted_under_its_lower_case_name() {
        let dir = protocol(Some("CREATE TABLE Sales AS SELECT 1 AS x, 2 AS y"));
        let out = tempfile::tempdir().unwrap();
        let rows = rows_from_run(dir.path(), &names(&["Sales"]), out.path(), false).unwrap();
        let NodeRows::Ready { tables, sample } = rows else {
            panic!("expected Ready, got {rows:?}");
        };
        assert!(!sample);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].0, "Sales");
        assert_eq!(tables[0].1, out.path().join("sales.parquet"));
        assert!(tables[0].1.is_file());

        let spec = "plot:\n  - mark: dot\n    data:\n      from: Sales\n";
        let injected = inject(spec, &NodeRows::Ready { tables, sample }).unwrap();
        assert!(injected.contains("sales.parquet"), "{injected}");
    }

    #[test]
    fn a_protocol_with_no_database_has_every_table_not_reached() {
        let dir = protocol(None);
        let out = tempfile::tempdir().unwrap();
        let rows = rows_from_run(dir.path(), &names(&["a", "b"]), out.path(), false).unwrap();
        assert_eq!(
            rows,
            NodeRows::NotReached {
                tables: names(&["a", "b"]),
                reasons: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn a_table_the_run_did_not_make_is_named_as_not_reached_and_the_rest_are_ready() {
        let dir = protocol(Some("CREATE TABLE a AS SELECT 1 AS x"));
        let out = tempfile::tempdir().unwrap();
        let rows = rows_from_run(dir.path(), &names(&["a", "b"]), out.path(), false).unwrap();
        assert_eq!(
            rows,
            NodeRows::NotReached {
                tables: names(&["b"]),
                reasons: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn the_database_is_left_unlocked_after_a_snapshot() {
        let dir = protocol(Some("CREATE TABLE a AS SELECT 1 AS x"));
        let out = tempfile::tempdir().unwrap();
        let rows = rows_from_run(dir.path(), &names(&["a"]), out.path(), false).unwrap();
        assert!(matches!(rows, NodeRows::Ready { .. }));
        let writer = duckdb::Connection::open(dir.path().join("local.duckdb"))
            .expect("a writer opens the database after the snapshot");
        writer.execute_batch("INSERT INTO a VALUES (2)").unwrap();
    }

    #[test]
    fn a_table_that_cannot_be_copied_is_not_reached_with_its_reason() {
        let dir = protocol(Some(
            "CREATE TABLE base AS SELECT 1 AS x; \
             CREATE VIEW Broken AS SELECT * FROM base; \
             DROP TABLE base; \
             CREATE TABLE ok AS SELECT 1 AS x",
        ));
        let out = tempfile::tempdir().unwrap();
        let rows = rows_from_run(dir.path(), &names(&["Broken", "ok"]), out.path(), false).unwrap();
        let NodeRows::NotReached { tables, reasons } = rows else {
            panic!("expected NotReached, got {rows:?}");
        };
        assert_eq!(tables, names(&["Broken"]));
        assert_eq!(reasons.keys().collect::<Vec<_>>(), vec!["Broken"]);
        assert!(reasons["Broken"].contains("copying it"), "{reasons:?}");
    }

    #[test]
    fn a_confined_snapshot_reads_the_same_rows() {
        let dir = protocol(Some("CREATE TABLE Sales AS SELECT 1 AS x"));
        let out = tempfile::tempdir().unwrap();
        let rows = rows_from_run(dir.path(), &names(&["Sales"]), out.path(), true).unwrap();
        let NodeRows::Ready { tables, .. } = rows else {
            panic!("expected Ready, got {rows:?}");
        };
        assert!(tables[0].1.is_file());
    }

    #[test]
    fn a_manifest_that_does_not_load_is_not_reached() {
        let dir = protocol(Some("CREATE TABLE a AS SELECT 1 AS x"));
        std::fs::write(dir.path().join("arcform.yaml"), "name: [unclosed\n").unwrap();
        let out = tempfile::tempdir().unwrap();
        let rows = rows_from_run(dir.path(), &names(&["a"]), out.path(), false).unwrap();
        assert_eq!(
            rows,
            NodeRows::NotReached {
                tables: names(&["a"]),
                reasons: BTreeMap::new(),
            }
        );
    }

    fn parquet_columns(path: &Path) -> Vec<String> {
        let conn = duckdb::Connection::open_in_memory().unwrap();
        let sql = format!(
            "DESCRIBE SELECT * FROM read_parquet('{}')",
            path.to_string_lossy().replace('\'', "''")
        );
        let mut stmt = conn.prepare(&sql).unwrap();
        stmt.query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn derived_step_snapshots_omit_internal_lineage_while_quarantine_and_raw_keep_them() {
        let dir = protocol(Some(
            "CREATE TABLE orders_filtered_by_status AS \
             SELECT 'orders.csv' AS __source_file, NULL::VARCHAR AS __source_part, \
             2::BIGINT AS __source_row, 101 AS order_id, 'returned' AS status, 49.5 AS total; \
             CREATE TABLE orders__failed AS \
             SELECT 'orders.csv' AS __source_file, NULL::VARCHAR AS __source_part, \
             3::BIGINT AS __source_row, 'total' AS \"column\", 'bad' AS \"value\"; \
             CREATE TABLE raw_orders AS \
             SELECT 'raw_orders.csv' AS __source_file, NULL::VARCHAR AS __source_part, \
             1::BIGINT AS __source_row, 101 AS order_id, 'returned' AS status; \
             CREATE TABLE raw_orders_filtered_by_status AS \
             SELECT 'raw_orders.csv' AS __source_file, NULL::VARCHAR AS __source_part, \
             1::BIGINT AS __source_row, 101 AS order_id, 'returned' AS status; \
             CREATE TABLE raw_raw_orders AS \
             SELECT 'raw_orders.csv' AS __source_file, NULL::VARCHAR AS __source_part, \
             1::BIGINT AS __source_row, '101' AS order_id; \
             CREATE TABLE partial_lineage AS \
             SELECT 7::BIGINT AS __source_row, 42 AS amount; \
             CREATE TABLE lineage_only AS \
             SELECT 'orders.csv' AS __source_file, 1::BIGINT AS __source_row;",
        ));
        // Declare `load_raw_orders` producing `raw_raw_orders`, matching what
        // opening `raw_orders.csv` writes: `raw_raw_orders` is a raw load
        // table, while the silver table `raw_orders` and its filtered step
        // `raw_orders_filtered_by_status` omit internal lineage columns.
        std::fs::create_dir_all(dir.path().join("models")).unwrap();
        std::fs::write(
            dir.path().join("models/01_load_raw_orders.sql"),
            "SELECT 1;\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("arcform.yaml"),
            "name: fixture\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: load_raw_orders\n    sql: models/01_load_raw_orders.sql\n    produces:\n      - raw_raw_orders\n",
        )
        .unwrap();
        arc::spec::Manifest::load(dir.path()).expect("fixture manifest loads");
        let out = tempfile::tempdir().unwrap();
        let wanted = names(&[
            "orders_filtered_by_status",
            "orders__failed",
            "raw_orders",
            "raw_orders_filtered_by_status",
            "raw_raw_orders",
            "partial_lineage",
            "lineage_only",
        ]);
        let rows = rows_from_run(dir.path(), &wanted, out.path(), false).unwrap();
        let NodeRows::Ready { tables, .. } = rows else {
            panic!("expected Ready, got {rows:?}");
        };
        let cols_of = |name: &str| {
            let path = &tables.iter().find(|(n, _)| n == name).unwrap().1;
            parquet_columns(path)
        };
        assert_eq!(
            cols_of("orders_filtered_by_status"),
            vec!["order_id", "status", "total"],
            "filtered step must omit __source_* staging columns"
        );
        assert_eq!(
            cols_of("orders__failed"),
            vec![
                "__source_file",
                "__source_part",
                "__source_row",
                "column",
                "value"
            ],
            "quarantine table must keep lineage columns"
        );
        assert_eq!(
            cols_of("raw_orders"),
            vec!["order_id", "status"],
            "silver table whose own name starts with raw_ must omit lineage columns"
        );
        assert_eq!(
            cols_of("raw_orders_filtered_by_status"),
            vec!["order_id", "status"],
            "filtered step over raw_orders must omit lineage columns"
        );
        assert_eq!(
            cols_of("raw_raw_orders"),
            vec!["__source_file", "__source_part", "__source_row", "order_id"],
            "declared raw load table must keep lineage columns"
        );
        assert_eq!(
            cols_of("partial_lineage"),
            vec!["amount"],
            "table with a subset of lineage columns omits only those present"
        );
        assert_eq!(
            cols_of("lineage_only"),
            vec!["__source_file", "__source_row"],
            "table with only lineage columns falls back instead of empty projection"
        );

        let verbatim_out = tempfile::tempdir().unwrap();
        let verbatim = rows_from_run_verbatim(
            dir.path(),
            &names(&["orders_filtered_by_status"]),
            verbatim_out.path(),
            false,
        )
        .unwrap();
        let NodeRows::Ready { tables, .. } = verbatim else {
            panic!("expected Ready verbatim snapshot, got {verbatim:?}");
        };
        assert_eq!(
            parquet_columns(&tables[0].1),
            vec![
                "__source_file",
                "__source_part",
                "__source_row",
                "order_id",
                "status",
                "total"
            ],
            "rows_from_run_verbatim keeps all columns for saved charts referencing lineage"
        );
    }
}

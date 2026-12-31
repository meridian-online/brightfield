//! In-memory source materialisation under a bounded memory budget and session column hiding.

use std::collections::BTreeSet;
use std::path::Path;

use duckdb::Connection;

use crate::error::EngineError;

use super::{escape_ident, Session};

/// The suffix a materialised source's backing table takes. Reserved as the
/// `__bf_` names are, and visible in a plan as the `Table` a composition's
/// leaves scan.
const MATERIALISED_SUFFIX: &str = "__bf_materialised";

/// DuckDB's own rendering of one of its settings, or `None` where it would not
/// answer.
pub(super) fn current_setting(conn: &Connection, name: &str) -> Option<String> {
    conn.query_row(
        &format!("SELECT current_setting('{name}')::VARCHAR"),
        [],
        |row| row.get::<_, String>(0),
    )
    .ok()
}

/// The smallest memory budget [`Session::materialise_source`] imposes on
/// itself, however little it is asked for.
///
/// 8 MiB, and the reason is that a budget can be small enough to take the
/// connection down with it. Measured on this build's DuckDB (`SELECT
/// version()` reports `v1.5.6`), `SET memory_limit='1B'` leaves the session
/// answering `Out of Memory Error` to `RESET memory_limit` itself — so the
/// budget could not be lifted afterwards and the next ordinary query failed
/// too. 8 MiB is the smallest value measured to refuse an over-budget copy
/// and still restore afterwards.
///
/// A caller asking for less gets this instead;
/// `a_budget_below_the_floor_is_raised_to_it_rather_than_breaking_the_session`
/// in `crates/brightfield-engine/tests/materialise_budget.rs` drives that
/// branch.
pub const MATERIALISE_BUDGET_FLOOR_BYTES: u64 = 8 * 1024 * 1024;

impl Session {
    /// **Read `name` once into a session-scoped table and point the view at
    /// it**, so a later statement over that name scans memory instead of
    /// re-reading and re-parsing the file — and refuse the copy, leaving the
    /// view exactly as it was, when it does not fit in `budget_bytes`.
    ///
    /// A `file:` source is a DuckDB view over `read_csv` / `read_parquet`, so
    /// a statement issued over it reads and re-parses the whole file. The cost
    /// of drawing anything is therefore a count of statements times the cost
    /// of one read, and that product is the wait before a file's first
    /// picture. This collapses the second factor: the file is read once, here,
    /// and the count stops mattering.
    ///
    /// # Why the budget is enforced rather than predicted
    ///
    /// The copy costs the table's width in memory, and the source does not say
    /// what that will be. The fixture that shows it is committed —
    /// `widening_parquet` in
    /// `crates/brightfield-shell/tests/open_materialise.rs`, four
    /// low-cardinality columns over 500,000 rows written as ZSTD — and
    /// `the_size_on_disk_and_the_footer_both_understate_what_the_copy_costs`
    /// measures all three numbers on this build's DuckDB: 12,419 bytes on
    /// disk, a Parquet footer summing `total_uncompressed_size` over its row
    /// groups to 1,139,201 bytes, and a 24,649,728-byte table. On-disk size is
    /// 1,985 times under the answer and the footer — the cheapest better
    /// estimate there is — is 21 times under it. A guard set against either is
    /// a guard in a different unit from the thing it guards.
    ///
    /// So the question is put to the component that can answer it.
    /// `memory_limit` is set to `budget_bytes` for the duration of the copy,
    /// with `max_temp_directory_size` at zero beside it — because a
    /// `memory_limit` on its own does not refuse an over-budget copy, it
    /// spills it. Measured on the same build, a copy under a 50 MB limit wrote
    /// 68,780,032 bytes into `temp_directory` and returned success. With
    /// spilling shut off, the same copy returns `Out of Memory Error`, the
    /// backing table is not left behind and the view still reads the file.
    ///
    /// **A budget that cannot be established is a refusal, not a licence.**
    /// `SET max_temp_directory_size` fails outright when the session has
    /// already spilled more than the new limit, so pressing on after a failed
    /// `SET` would perform the very unbounded copy the budget is here to
    /// prevent. Both settings are put back before this returns, down the
    /// refusing branch as well as the copying one.
    ///
    /// The copy is a plain table, not a TEMP one, so a reader on a cloned
    /// connection ([`Session::region_reader`]) can see it; the session's
    /// database is in memory, so it never reaches disk either way.
    ///
    /// The view is replaced rather than dropped, so `name` still resolves and
    /// an emitted query is byte-identical to what it was. What changes is what
    /// the plan reads: a `Table` leaf rather than a file one, which is the
    /// difference [`crate::ScanTally::file_reads`] reports.
    ///
    /// Derived state goes with it — the SQL cache, the fact cache and any cube
    /// — because a source that has been re-read is a source whose answers were
    /// computed against something else.
    ///
    /// The branches are driven by `crates/brightfield-engine/tests/materialise_budget.rs`.
    ///
    /// # Errors
    ///
    /// DuckDB would not establish the budget; or refused the copy, because it
    /// did not fit `budget_bytes` or for its own reasons; or would not replace
    /// the view. In the first two cases the source is untouched — the budget
    /// and the copy both run before the view does.
    pub fn materialise_source(&mut self, name: &str, budget_bytes: u64) -> Result<(), EngineError> {
        let quoted = name.replace('"', "\"\"");
        let table = format!("{name}{MATERIALISED_SUFFIX}").replace('"', "\"\"");
        let copy = format!("CREATE TABLE \"{table}\" AS SELECT * FROM \"{quoted}\"");
        self.record_scan(&copy);

        // No baseline, no copy. Narrowing a limit this session cannot put back
        // would leave every later query running under the budget, which costs
        // far more than the slow open declining here costs.
        let Some((memory_limit, temp_size)) = self.copy_budget_baseline.clone() else {
            return Err(EngineError::CopyUnbounded {
                source_name: name.to_string(),
                reason: "this session could not read back the memory settings \
                         it would have to put back afterwards"
                    .to_string(),
            });
        };

        // `B` is not decoration: DuckDB's parser rejects a bare byte count
        // ("Unknown unit for memory"), so a budget written without a unit
        // would fail the SET and, by the rule above, decline the copy.
        let budget = budget_bytes.max(MATERIALISE_BUDGET_FLOOR_BYTES);
        if let Err(cause) = self.conn.execute_batch(&format!(
            "SET memory_limit='{budget}B'; SET max_temp_directory_size='0B';"
        )) {
            // Half of it may have applied: `execute_batch` stops at the
            // statement that failed, and the failure observed here is the
            // second one.
            let _ = self.restore_copy_budget(&memory_limit, &temp_size);
            return Err(EngineError::ConnectionFailed { cause });
        }
        let copied = self.conn.execute_batch(&copy);
        // Restoring is reported ahead of a copy failure when both fail. A copy
        // that did not fit costs a slower open and nothing else; a session
        // left at the budget cannot run the next query at all, and that is the
        // condition the caller has to hear about.
        self.restore_copy_budget(&memory_limit, &temp_size)
            .map_err(|cause| EngineError::ConnectionFailed { cause })?;
        copied.map_err(|cause| EngineError::ConnectionFailed { cause })?;

        let repoint = format!("CREATE OR REPLACE VIEW \"{quoted}\" AS SELECT * FROM \"{table}\"");
        self.conn
            .execute_batch(&repoint)
            .map_err(|cause| EngineError::ConnectionFailed { cause })?;
        self.materialised_plain.insert(name.to_string());
        self.invalidate_derived_state();
        Ok(())
    }

    /// The backing base-table name when `name` is currently an unreshaped
    /// materialised copy, allowing profiling to address `rowid` directly.
    pub(crate) fn plain_materialised_table(&self, name: &str) -> Option<String> {
        self.materialised_plain
            .contains(name)
            .then(|| format!("{name}{MATERIALISED_SUFFIX}"))
    }

    /// Point the view `name` at its copy ([`Session::materialise_source`])
    /// again, reshaped: for each `(column, kept)` of `put_back`, `kept` is read
    /// in `column`'s place and is not listed under its own name; then each of
    /// `derived` is projected beside the columns, as a spec that derives
    /// columns declares them.
    ///
    /// For a copy whose source cast a column and also kept the text it was
    /// cast from: a cast that should not stand is put back as the text, where
    /// the column stood, without a second read of the file. The copy itself is
    /// not changed.
    ///
    /// # Errors
    ///
    /// DuckDB's, when `name` has no copy, a column is not in it, or a
    /// projection does not bind.
    pub fn reshape_copy(
        &mut self,
        name: &str,
        put_back: &[(String, String)],
        derived: &[String],
    ) -> Result<(), EngineError> {
        let quoted = escape_ident(name);
        let table = escape_ident(&format!("{name}{MATERIALISED_SUFFIX}"));
        let mut rows = format!("SELECT * FROM \"{table}\"");
        if !put_back.is_empty() {
            let kept: Vec<String> = put_back
                .iter()
                .map(|(_, kept)| format!("\"{}\"", escape_ident(kept)))
                .collect();
            let replaced: Vec<String> = put_back
                .iter()
                .map(|(column, kept)| {
                    format!("\"{}\" AS \"{}\"", escape_ident(kept), escape_ident(column))
                })
                .collect();
            rows = format!(
                "SELECT * EXCLUDE ({}) REPLACE ({}) FROM \"{table}\"",
                kept.join(", "),
                replaced.join(", ")
            );
        }
        if !derived.is_empty() {
            rows = format!("SELECT *, {} FROM ({rows})", derived.join(", "));
        }
        self.conn
            .execute_batch(&format!("CREATE OR REPLACE VIEW \"{quoted}\" AS {rows};"))
            .map_err(|cause| EngineError::ConnectionFailed { cause })?;
        self.materialised_plain.remove(name);
        self.invalidate_derived_state();
        Ok(())
    }

    /// Make the view `name` over the local Parquet file `file`, for a spec about to be swapped in
    /// that declares a source this session was not loaded with: [`Session::reload_spec`] makes no
    /// views. The file's footer is read as the view is made, so a missing or damaged file is
    /// refused here and the session is left as it was.
    ///
    /// # Errors
    ///
    /// DuckDB's, when the file cannot be read as Parquet.
    pub fn add_parquet_source(&mut self, name: &str, file: &Path) -> Result<(), EngineError> {
        let sql = format!(
            "CREATE OR REPLACE VIEW \"{}\" AS SELECT * FROM read_parquet('{}')",
            escape_ident(name),
            file.to_string_lossy().replace('\'', "''")
        );
        self.conn
            .execute_batch(&sql)
            .map_err(|cause| EngineError::DdlFailed {
                source_name: name.to_string(),
                sql,
                cause,
            })?;
        self.materialised_plain.remove(name);
        self.remote_sources.remove(name);
        self.invalidate_derived_state();
        Ok(())
    }

    /// Columns a reader of this session's rows is not shown: the grid leaves
    /// them out. Empty unless [`Session::set_hidden_columns`] named some.
    #[must_use]
    pub fn hidden_columns(&self) -> &BTreeSet<String> {
        &self.hidden_columns
    }

    /// Name the columns [`Session::hidden_columns`] reports.
    pub fn set_hidden_columns(&mut self, columns: BTreeSet<String>) {
        self.hidden_columns = columns;
    }

    /// Put `memory_limit` and `max_temp_directory_size` back to the values
    /// captured at load, after [`Session::materialise_source`] narrowed them
    /// for one copy.
    ///
    /// **Back to the captured rendering, which is one step off the original
    /// value and stays there.** `current_setting('memory_limit')` renders the
    /// limit rounded, so setting its own output back lands slightly under:
    /// measured, a `12.7 GiB` default restores to a limit that renders
    /// `12.6 GiB`. It happens once, because the captured string is fixed at
    /// load and every restore sets that same string rather than re-reading —
    /// re-reading ratcheted 12.7 to 12.6 to 12.5 GiB over three cycles. The
    /// property here is stability, not exactness.
    ///
    /// **`SET` to the captured values, and deliberately not `RESET`.** On this
    /// build's DuckDB `RESET memory_limit` returns success and leaves
    /// `current_setting('memory_limit')` reading the default again **while the
    /// buffer pool goes on enforcing the narrowed limit** — measured, a query
    /// needing 8 MiB after a `RESET` from an 8 MiB budget still failed with
    /// `(7.8 MiB/8.0 MiB used)`, and the same query after a `SET` back
    /// succeeded. A restore that reads back correct and is not in force is the
    /// worst shape a restore can have, because nothing downstream can detect
    /// it; `a_refused_copy_leaves_the_session_able_to_run_a_query_far_larger_than_the_budget`
    /// is what holds it.
    fn restore_copy_budget(
        &self,
        memory_limit: &str,
        temp_size: &str,
    ) -> Result<(), duckdb::Error> {
        let quoted_memory = memory_limit.replace('\'', "''");
        let quoted_temp = temp_size.replace('\'', "''");
        self.conn.execute_batch(&format!(
            "SET memory_limit='{quoted_memory}'; \
             SET max_temp_directory_size='{quoted_temp}';"
        ))
    }

    /// **What the copies this session has made are costing it**, in bytes —
    /// DuckDB's own accounting, the `IN_MEMORY_TABLE` row of
    /// `duckdb_memory()`.
    ///
    /// This is the figure [`Session::materialise_source`]'s budget is
    /// denominated in, read back after the fact, so a caller can say what an
    /// open actually spent rather than what it was allowed to spend. `0`
    /// before anything is copied; `None` where DuckDB declined the question.
    #[must_use]
    pub fn in_memory_table_bytes(&self) -> Option<u64> {
        self.conn
            .query_row(
                "SELECT memory_usage_bytes FROM duckdb_memory() \
                 WHERE tag = 'IN_MEMORY_TABLE'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .ok()
            .and_then(|n| u64::try_from(n).ok())
    }
}

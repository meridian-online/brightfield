//! Step row queries, windowed grid reads, hover point and bin probes, unmatched keys, and distinct column values.

use std::collections::BTreeSet;

use brightfield_spec::ast::{table_named, MarkData, SpecValue, TableSource};
use brightfield_sql::emit::{
    collect_marks, emit_rows_query, rows_source, selection_node, RowsAudience,
};
use brightfield_sql::ir::{Predicate, ScalarValue, SelectionPredicate};
use brightfield_sql::lower::compile_selection;
use duckdb::arrow::record_batch::RecordBatch;
use duckdb::Connection;

use crate::error::{self, EngineError};
use crate::nearest;

use super::{
    collect_column_refs, condition_has_star, escape_ident, gate_condition, gate_order,
    ordered_window_sql, serialized_sql, stored_order_window_sql, unordered_window_sql, Session,
};

/// Parameters for [`Session::table_input_page`].
#[derive(Debug, Clone, Copy)]
pub struct TableInputQuery<'a> {
    /// Table reference from `from:` (plain name, `$param`, or schema-qualified).
    pub source: &'a TableSource,
    /// Optional explicit column projection (`None` = `SELECT *`).
    pub columns: Option<&'a [String]>,
    /// Optional `filterBy:` selection name.
    pub filter_by: Option<&'a str>,
    /// Input's contributor path for crossfilter self-exclusion.
    pub self_source: &'a str,
    /// Optional `(column, descending)` sort order.
    pub sort: Option<(&'a str, bool)>,
    /// Starting row offset for this batch.
    pub offset: usize,
    /// Maximum rows to return in this batch.
    pub limit: usize,
}

/// Column metadata for one column of an `input: table` page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableInputColumn {
    /// Source column name.
    pub name: String,
    /// `true` for numeric Arrow types (default right-aligned in Mosaic tables).
    pub is_numeric: bool,
}

/// One loaded row of an `input: table` page, carrying both display strings and
/// typed SQL scalars for `PointSet` selection clauses.
#[derive(Debug, Clone, PartialEq)]
pub struct TableInputRow {
    /// Formatted cell text for each displayed column.
    pub cells: Vec<String>,
    /// Typed scalar value (or `None` for SQL `NULL`) for each displayed column.
    pub values: Vec<Option<ScalarValue>>,
}

/// One paged batch of rows queried for an `input: table` widget.
#[derive(Debug, Clone, PartialEq)]
pub struct TableInputPage {
    /// Column metadata in display order.
    pub columns: Vec<TableInputColumn>,
    /// Total filtered row count in DuckDB across batches.
    pub total_rows: usize,
    /// Rows in this batch (`offset..offset+rows.len()`).
    pub rows: Vec<TableInputRow>,
}

/// Read one Arrow cell as `(display_text, Option<ScalarValue>)` for `input: table`.
fn table_cell_at(
    array: &dyn duckdb::arrow::array::Array,
    row: usize,
) -> (String, Option<ScalarValue>) {
    use duckdb::arrow::array::{
        BooleanArray, Float32Array, Float64Array, Int16Array, Int32Array, Int64Array, Int8Array,
        LargeStringArray, StringArray, StringViewArray, TimestampMicrosecondArray,
        TimestampMillisecondArray, TimestampNanosecondArray, TimestampSecondArray, UInt16Array,
        UInt32Array, UInt64Array, UInt8Array,
    };
    use duckdb::arrow::datatypes::{DataType, TimeUnit};

    if array.is_null(row) {
        return (String::new(), None);
    }
    let any = array.as_any();
    match array.data_type() {
        DataType::Utf8 => {
            let s = any
                .downcast_ref::<StringArray>()
                .map(|a| a.value(row).to_string())
                .unwrap_or_default();
            (s.clone(), Some(ScalarValue::Text(s)))
        }
        DataType::LargeUtf8 => {
            let s = any
                .downcast_ref::<LargeStringArray>()
                .map(|a| a.value(row).to_string())
                .unwrap_or_default();
            (s.clone(), Some(ScalarValue::Text(s)))
        }
        DataType::Utf8View => {
            let s = any
                .downcast_ref::<StringViewArray>()
                .map(|a| a.value(row).to_string())
                .unwrap_or_default();
            (s.clone(), Some(ScalarValue::Text(s)))
        }
        DataType::Boolean => {
            let b = any
                .downcast_ref::<BooleanArray>()
                .is_some_and(|a| a.value(row));
            (b.to_string(), Some(ScalarValue::Bool(b)))
        }
        DataType::Int8 => {
            let v = i64::from(any.downcast_ref::<Int8Array>().map_or(0, |a| a.value(row)));
            (v.to_string(), Some(ScalarValue::Int(v)))
        }
        DataType::Int16 => {
            let v = i64::from(any.downcast_ref::<Int16Array>().map_or(0, |a| a.value(row)));
            (v.to_string(), Some(ScalarValue::Int(v)))
        }
        DataType::Int32 => {
            let v = i64::from(any.downcast_ref::<Int32Array>().map_or(0, |a| a.value(row)));
            (v.to_string(), Some(ScalarValue::Int(v)))
        }
        DataType::Int64 => {
            let v = any.downcast_ref::<Int64Array>().map_or(0, |a| a.value(row));
            (v.to_string(), Some(ScalarValue::Int(v)))
        }
        DataType::UInt8 => {
            let v = i64::from(any.downcast_ref::<UInt8Array>().map_or(0, |a| a.value(row)));
            (v.to_string(), Some(ScalarValue::Int(v)))
        }
        DataType::UInt16 => {
            let v = i64::from(
                any.downcast_ref::<UInt16Array>()
                    .map_or(0, |a| a.value(row)),
            );
            (v.to_string(), Some(ScalarValue::Int(v)))
        }
        DataType::UInt32 => {
            let v = i64::from(
                any.downcast_ref::<UInt32Array>()
                    .map_or(0, |a| a.value(row)),
            );
            (v.to_string(), Some(ScalarValue::Int(v)))
        }
        DataType::UInt64 => {
            let raw = any
                .downcast_ref::<UInt64Array>()
                .map_or(0, |a| a.value(row));
            let text = raw.to_string();
            let scalar = i64::try_from(raw)
                .map(ScalarValue::Int)
                .unwrap_or_else(|_| ScalarValue::RawNumber(text.clone()));
            (text, Some(scalar))
        }
        DataType::Float32 => {
            let v = f64::from(
                any.downcast_ref::<Float32Array>()
                    .map_or(0.0, |a| a.value(row)),
            );
            let scalar = if v.is_finite() {
                ScalarValue::Float(v)
            } else {
                ScalarValue::Text(v.to_string().to_lowercase())
            };
            (format_table_float(v), Some(scalar))
        }
        DataType::Float64 => {
            let v = any
                .downcast_ref::<Float64Array>()
                .map_or(0.0, |a| a.value(row));
            let scalar = if v.is_finite() {
                ScalarValue::Float(v)
            } else {
                ScalarValue::Text(v.to_string().to_lowercase())
            };
            (format_table_float(v), Some(scalar))
        }
        DataType::Decimal128(_, _) | DataType::Decimal256(_, _) => {
            let text =
                duckdb::arrow::util::display::array_value_to_string(array, row).unwrap_or_default();
            (text.clone(), Some(ScalarValue::RawNumber(text)))
        }
        DataType::Date32 | DataType::Date64 => {
            let text =
                duckdb::arrow::util::display::array_value_to_string(array, row).unwrap_or_default();
            (text.clone(), Some(ScalarValue::Text(text)))
        }
        DataType::Timestamp(unit, tz) => {
            let us = match unit {
                TimeUnit::Second => any
                    .downcast_ref::<TimestampSecondArray>()
                    .map_or(0, |a| a.value(row))
                    .saturating_mul(1_000_000),
                TimeUnit::Millisecond => any
                    .downcast_ref::<TimestampMillisecondArray>()
                    .map_or(0, |a| a.value(row))
                    .saturating_mul(1_000),
                TimeUnit::Microsecond => any
                    .downcast_ref::<TimestampMicrosecondArray>()
                    .map_or(0, |a| a.value(row)),
                TimeUnit::Nanosecond => {
                    any.downcast_ref::<TimestampNanosecondArray>()
                        .map_or(0, |a| a.value(row))
                        / 1_000
                }
            };
            let text =
                duckdb::arrow::util::display::array_value_to_string(array, row).unwrap_or_default();
            let scalar = if tz.is_some() {
                ScalarValue::TimestampTzMicros(us)
            } else {
                ScalarValue::TimestampMicros(us)
            };
            (text, Some(scalar))
        }
        _ => {
            let s =
                duckdb::arrow::util::display::array_value_to_string(array, row).unwrap_or_default();
            (s.clone(), Some(ScalarValue::Text(s)))
        }
    }
}

fn format_table_float(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}

fn is_numeric_arrow_type(dt: &duckdb::arrow::datatypes::DataType) -> bool {
    use duckdb::arrow::datatypes::DataType;
    dt.is_integer()
        || matches!(
            dt,
            DataType::Float16
                | DataType::Float32
                | DataType::Float64
                | DataType::Decimal128(_, _)
                | DataType::Decimal256(_, _)
        )
}

/// The ordered distinct values of a source column, resolved for a
/// data-derived input widget's options. Produced by
/// [`Session::distinct_values`].
#[derive(Debug, Clone, PartialEq)]
pub struct DistinctValues {
    /// The distinct values in `ORDER BY value` order (NULL rows excluded),
    /// each in its native [`SpecValue`] variant.
    pub values: Vec<SpecValue>,
    /// `true` when the column held more than the requested cap of distinct
    /// values and `values` was truncated to the cap.
    pub truncated: bool,
}

/// The rows of a table that matched no shape through its key, as
/// [`Session::unmatched`] counts them: how many, and the values of the
/// analyst's own column they hold.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Unmatched {
    /// Every row whose key is null, over the whole table.
    pub rows: u64,
    /// Up to five of the values those rows hold, each with its count of rows,
    /// most rows first and ties in the order of the value. A null or blank
    /// value is named [`UNMATCHED_BLANK`].
    pub top: Vec<(String, u64)>,
}

/// How [`Unmatched::top`] names a value that is null, or blank once trimmed.
pub const UNMATCHED_BLANK: &str = "(blank)";

/// How many values [`Unmatched::top`] holds at most.
const UNMATCHED_TOP: usize = 5;

/// Read one cell of an Arrow array as its native [`SpecValue`] variant —
/// the typed bridge for [`Session::distinct_values`]. `None` for an Arrow
/// type with no `SpecValue` mapping (the caller surfaces an honest error
/// rather than silently stringifying).
fn spec_value_at(array: &dyn duckdb::arrow::array::Array, row: usize) -> Option<SpecValue> {
    use duckdb::arrow::array::{
        BooleanArray, Float32Array, Float64Array, Int16Array, Int32Array, Int64Array, Int8Array,
        LargeStringArray, StringArray, StringViewArray, UInt16Array, UInt32Array, UInt64Array,
        UInt8Array,
    };
    use duckdb::arrow::datatypes::DataType;
    let any = array.as_any();
    match array.data_type() {
        DataType::Utf8 => any
            .downcast_ref::<StringArray>()
            .map(|a| SpecValue::String(a.value(row).to_string())),
        DataType::LargeUtf8 => any
            .downcast_ref::<LargeStringArray>()
            .map(|a| SpecValue::String(a.value(row).to_string())),
        DataType::Utf8View => any
            .downcast_ref::<StringViewArray>()
            .map(|a| SpecValue::String(a.value(row).to_string())),
        DataType::Boolean => any
            .downcast_ref::<BooleanArray>()
            .map(|a| SpecValue::Bool(a.value(row))),
        DataType::Int8 => any
            .downcast_ref::<Int8Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::Int16 => any
            .downcast_ref::<Int16Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::Int32 => any
            .downcast_ref::<Int32Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::Int64 => any
            .downcast_ref::<Int64Array>()
            .map(|a| SpecValue::Integer(a.value(row))),
        DataType::UInt8 => any
            .downcast_ref::<UInt8Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::UInt16 => any
            .downcast_ref::<UInt16Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::UInt32 => any
            .downcast_ref::<UInt32Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::UInt64 => any
            .downcast_ref::<UInt64Array>()
            .and_then(|a| i64::try_from(a.value(row)).ok())
            .map(SpecValue::Integer),
        DataType::Float32 => any
            .downcast_ref::<Float32Array>()
            .map(|a| SpecValue::Float(f64::from(a.value(row)))),
        DataType::Float64 => any
            .downcast_ref::<Float64Array>()
            .map(|a| SpecValue::Float(a.value(row))),
        _ => None,
    }
}

/// Turn what the nearest-row query returned into a [`nearest::NearestRead`].
///
/// The query casts each projected column to `VARCHAR`, so the whole batch is
/// one array type and there is no per-type dispatch here. A cell that is SQL
/// NULL is dropped rather than rendered — see [`nearest::NearestRead::cells`].
///
/// `rows` is summed across batches rather than read off the first, because a
/// read that lost its bound is exactly the case this number exists to report
/// and DuckDB chunks a large result. `cells` comes from the first row of the
/// first non-empty batch, which is the nearest one: the query orders by
/// distance.
fn read_nearest(batches: &[RecordBatch], probe: &nearest::NearestProbe) -> nearest::NearestRead {
    use duckdb::arrow::array::{Array, StringArray};

    let rows: usize = batches.iter().map(RecordBatch::num_rows).sum();
    let mut cells = Vec::new();
    if let Some(batch) = batches.iter().find(|b| b.num_rows() > 0) {
        for column in &probe.read {
            let Some(array) = batch
                .column_by_name(column)
                .and_then(|a| a.as_any().downcast_ref::<StringArray>())
            else {
                continue;
            };
            if array.is_null(0) {
                continue;
            }
            cells.push(nearest::NearestCell {
                column: column.clone(),
                value: array.value(0).to_string(),
            });
        }
    }
    nearest::NearestRead { rows, cells }
}

/// Turn what [`nearest::bin_at_sql`] returned into a [`nearest::BinRead`].
fn read_bin(
    batches: &[RecordBatch],
    source_column: String,
    group_column: Option<String>,
) -> Option<nearest::BinRead> {
    use duckdb::arrow::array::{Array, Float64Array, Int64Array, StringArray};

    let batch = batches.iter().find(|b| b.num_rows() > 0)?;
    let lows = batch
        .column_by_name(nearest::BIN_HOVER_LO_COL)?
        .as_any()
        .downcast_ref::<Float64Array>()?;
    let highs = batch
        .column_by_name(nearest::BIN_HOVER_HI_COL)?
        .as_any()
        .downcast_ref::<Float64Array>()?;
    let counts = batch
        .column_by_name(nearest::BIN_HOVER_COUNT_COL)?
        .as_any()
        .downcast_ref::<Int64Array>()?;
    if lows.is_null(0) || highs.is_null(0) || counts.is_null(0) {
        return None;
    }
    let low = lows.value(0);
    let high = highs.value(0);
    if !low.is_finite() || !high.is_finite() {
        return None;
    }
    let count = u64::try_from(counts.value(0)).ok()?;
    let group = group_column.and_then(|col| {
        let values = batch
            .column_by_name(nearest::BIN_HOVER_GROUP_COL)?
            .as_any()
            .downcast_ref::<StringArray>()?;
        if values.is_null(0) {
            return None;
        }
        Some((col, values.value(0).to_string()))
    });
    Some(nearest::BinRead {
        low,
        high,
        step: high - low,
        count,
        source_column,
        group,
    })
}

/// What `Session::bin_at` reads a binned rect's bars by.
struct BinnedRect {
    axis: nearest::BinAxis,
    low: String,
    count: String,
    /// The column of the first channel that splits the bars, and what a person
    /// calls it.
    group: Option<(String, String)>,
    /// What a person calls the binned value.
    of: String,
    is_date: bool,
}

/// The bars of `mark` over `table`, for a rect that counts the rows in each bin of one axis.
/// `None` for any other mark, and for a rect that measures something else,
/// which has no count to report.
fn binned_rect(
    mark: &brightfield_spec::ast::Mark,
    table: &str,
    dates: &BTreeSet<(String, String)>,
) -> Option<BinnedRect> {
    use brightfield_spec::ast::{AggregateFunc, ValueOrParamRef};
    use brightfield_spec::transform::{
        channel_output, computed_column, splitting_channels, ChannelExpr, TransformName,
    };
    if !mark.kind.bins_positionally() {
        return None;
    }
    let value = |key: &str| match mark.options.get(key) {
        Some(ValueOrParamRef::Value(value)) => Some(value),
        _ => None,
    };
    let (axis, low, of, is_date) = [("x", nearest::BinAxis::X), ("y", nearest::BinAxis::Y)]
        .into_iter()
        .find_map(|(key, axis)| match value(key)? {
            SpecValue::Bin { operand, .. } => Some((
                axis,
                operand.name().to_string(),
                nearest::bin_source_column(operand),
                dates.contains(&(table.to_string(), operand.sql())),
            )),
            SpecValue::Transform(t) => {
                let (operand, options) = t.as_bin()?;
                let is_date = match options.interval.as_deref() {
                    Some("number") => false,
                    None => operand
                        .to_sql()
                        .is_some_and(|sql| dates.contains(&(table.to_string(), sql))),
                    Some(_) => true,
                };
                Some((axis, computed_column(key), operand.label(), is_date))
            }
            _ => None,
        })?;
    let measured_on = match axis {
        nearest::BinAxis::X => "y",
        nearest::BinAxis::Y => "x",
    };
    let count = match value(measured_on)? {
        SpecValue::Aggregate {
            func: AggregateFunc::Count,
            ..
        } => nearest::DENSITY_COUNT_COL.to_string(),
        SpecValue::Transform(t) => match &t.expr {
            ChannelExpr::Call(call) if call.name == TransformName::Count && !call.is_window() => {
                computed_column(measured_on)
            }
            _ => return None,
        },
        _ => return None,
    };
    // The first channel that splits the bars names the segment.
    let group = splitting_channels(mark)
        .first()
        .and_then(|key| channel_output(mark, key))
        .map(|split| (split.column, split.label));
    Some(BinnedRect {
        axis,
        low,
        count,
        group,
        of,
        is_date,
    })
}

/// A read-only view of a session's database on its own connection, `Send` so a
/// worker thread can run a query while the UI thread keeps drawing.
///
/// It reads what the database holds: the tables and views the session made.
/// DuckDB TEMP tables belong to the connection that made them, so a cube the
/// session built is invisible here. A source copied in with
/// [`Session::materialise_source`] is a plain table and is visible.
pub struct RegionReader {
    conn: Connection,
    interrupt: std::sync::Arc<duckdb::InterruptHandle>,
}

impl RegionReader {
    /// Run `sql` and return its Arrow batches. Touches neither of the
    /// session's caches.
    ///
    /// # Errors
    ///
    /// DuckDB's, including the error an [`Self::interrupt`] causes.
    pub fn query(&self, sql: &str) -> Result<Vec<RecordBatch>, duckdb::Error> {
        crate::query_arrow_batches(&self.conn, sql).map(|(_, batches)| batches)
    }

    /// [`Self::query`], giving up before preparing, between `prepare` and
    /// execution, and between Arrow batches once `cancelled` is set.
    ///
    /// DuckDB does not check [`Self::interrupt`] while `prepare` parses,
    /// binds and optimises `sql`, and clears a pending interrupt when
    /// `query_arrow` begins. Checking `cancelled` right after `prepare` stops
    /// a run cancelled during `prepare` from starting execution at all
    /// (`query_while_stops_between_prepare_and_execution`).
    ///
    /// # Errors
    ///
    /// DuckDB's, including the error an [`Self::interrupt`] causes.
    pub fn query_unless(
        &self,
        sql: &str,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<Vec<RecordBatch>>, duckdb::Error> {
        self.query_while(sql, || cancelled.load(std::sync::atomic::Ordering::Acquire))
    }

    fn query_while(
        &self,
        sql: &str,
        mut stopped: impl FnMut() -> bool,
    ) -> Result<Option<Vec<RecordBatch>>, duckdb::Error> {
        if stopped() {
            return Ok(None);
        }
        crate::with_read_transaction(&self.conn, || {
            let mut stmt = self.conn.prepare(sql)?;
            if stopped() {
                return Ok(None);
            }
            let arrow = stmt.query_arrow(duckdb::params![])?;
            let mut batches = Vec::new();
            for batch in arrow {
                if stopped() {
                    return Ok(None);
                }
                batches.push(batch);
            }
            Ok(Some(batches))
        })
    }

    /// [`Session::rebin_numeric_column`] on this reader's connection: the same
    /// statement over `table`, so a worker can bin a column of the session's
    /// rows again while the session's own connection keeps serving the window.
    /// An [`Self::interrupt`] stops it with DuckDB's words.
    ///
    /// # Errors
    ///
    /// As [`Session::rebin_numeric_column`].
    pub fn rebin_numeric_column(
        &self,
        table: &str,
        column: &str,
        where_sql: Option<&str>,
        scale: crate::RebinScale,
    ) -> Result<crate::NumericRebin, String> {
        crate::Profiler::plain(&self.conn).rebin_numeric_column(table, column, where_sql, scale)
    }

    /// [`Session::rebin_numeric_path`] on this reader's connection, for a
    /// top-level column or a struct leaf field path.
    ///
    /// # Errors
    ///
    /// As [`Session::rebin_numeric_path`].
    pub fn rebin_numeric_path(
        &self,
        table: &str,
        column: &str,
        struct_path: &[String],
        where_sql: Option<&str>,
        scale: crate::RebinScale,
    ) -> Result<crate::NumericRebin, String> {
        crate::Profiler::plain(&self.conn).rebin_numeric_path(
            table,
            column,
            struct_path,
            where_sql,
            scale,
        )
    }

    /// Stop the query this reader is running, from any thread. The running
    /// [`Self::query`] returns an error. An interrupt issued before a query
    /// starts is lost, because DuckDB clears it at statement start.
    pub fn interrupt(&self) {
        self.interrupt.interrupt();
    }

    /// The handle [`Self::interrupt`] uses, to hand to a thread other than the
    /// one that owns the reader: the connection is `Send` but not `Sync`, so
    /// the thread running a query holds the reader and cannot share it.
    #[must_use]
    pub fn interrupt_handle(&self) -> std::sync::Arc<duckdb::InterruptHandle> {
        std::sync::Arc::clone(&self.interrupt)
    }
}

/// A view of a step's rows: a condition that narrows them and an order that
/// sorts them, each SQL text used as written under the one-statement rule. A
/// view is an argument to a read, not session state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct RowsView {
    /// A SQL condition the rows must meet.
    pub condition: Option<String>,
    /// A SQL `ORDER BY` list the rows are sorted by.
    pub order: Option<String>,
}

/// One cell, as a literal a condition can compare a column to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellLiteral {
    /// The cell is NULL, which no `=` matches.
    Null,
    /// SQL literal text equal to the cell.
    Value(String),
}

impl Session {
    /// Execute the ROW-LEVEL query for a mark's step — every column of the
    /// step's materialisation, under the current `param_state` and
    /// `selection_state`. This is the tabular ("grid") surface's read path.
    ///
    /// It shares the mark's live selection predicate with [`Self::execute_mark`]
    /// bit-for-bit **at [`RowsAudience::Plot`]**: both go through
    /// `brightfield_sql`'s one selection-compile path (`emit_rows_query` reuses
    /// the same `compile_selection` as `emit_query`), so a grid and a chart at
    /// the same step issue two queries over the SAME source view with the SAME
    /// `WHERE`. At [`RowsAudience::Reader`] the `WHERE` is deliberately the
    /// selection's value instead — see the enum. Neither filters a materialised
    /// batch client-side; the predicate is in the SQL.
    ///
    /// Errors as [`Self::execute_mark`]: a mark without a `from`-source (inline
    /// data) has no materialisation to tabulate and returns
    /// [`EngineError::EmitFailed`].
    pub fn execute_step_rows(
        &mut self,
        index: usize,
        audience: RowsAudience,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let emitted = emit_rows_query(&self.spec, index, params, selections_ref, audience)
            .map_err(|e| EngineError::EmitFailed { cause: e })?;

        let mark_kind = self.mark_kind_at(index);
        self.execute_emitted_unrecorded(index, &mark_kind, &emitted)
    }

    /// The emitted rows SQL for a mark's step under the CURRENT
    /// `param_state` / `selection_state` — the single string both
    /// [`Self::execute_step_rows`] and the windowed reads below wrap. One
    /// emission path (`emit_rows_query`, the same `compile_selection` the
    /// chart's `emit_query` uses), so every step-rows surface — full read,
    /// count, window — queries the identical filtered row set by construction.
    fn step_rows_sql(&self, index: usize, audience: RowsAudience) -> Result<String, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        emit_rows_query(&self.spec, index, params, selections_ref, audience)
            .map(|emitted| emitted.sql)
            .map_err(|e| EngineError::EmitFailed { cause: e })
    }

    /// A mark's rows as the plot draws them, with the spec's parameters and
    /// **no selection at all**: what a region of dense points describes is the
    /// plot's own view, so a brush on another plot must not redraw it.
    ///
    /// The same emitter as `step_rows_sql`, called with no selections
    /// where that one passes the held ones.
    ///
    /// # Errors
    ///
    /// Emit failure for an inline or data-less mark.
    pub fn region_rows_sql(&self, index: usize) -> Result<String, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        emit_rows_query(&self.spec, index, params, None, RowsAudience::Plot)
            .map(|emitted| emitted.sql)
            .map_err(|e| EngineError::EmitFailed { cause: e })
    }

    /// A reader on a second connection to this session's database, for a
    /// worker thread: the regions' reads, and the grid's read ahead of a
    /// scroll. Tables and views the session made are visible to it;
    /// connection-local TEMP tables are not (see [`RegionReader`]).
    /// [`Session::materialise_source`] narrows global memory settings while it
    /// copies, so a region read should not run during an open's materialise.
    ///
    /// # Errors
    ///
    /// DuckDB would not open the second connection.
    pub fn region_reader(&self) -> Result<RegionReader, EngineError> {
        let conn = self
            .conn
            .try_clone()
            .map_err(|cause| EngineError::ConnectionFailed { cause })?;
        Ok(RegionReader {
            interrupt: conn.interrupt_handle(),
            conn,
        })
    }

    /// The row COUNT of a mark's step materialisation under the current
    /// interaction state — `count(*)` over the exact SQL
    /// [`Self::execute_step_rows`] runs, evaluated inside DuckDB.
    ///
    /// This is one half of the tabular surface's *windowed* read path (the
    /// other is [`Self::execute_step_rows_window`]): a virtualised grid sizes
    /// its scroll range from this count and then queries only the visible
    /// window, so a step larger than memory is never materialised client-side.
    /// Unlike the window read, this wrap imposes no `ORDER BY`: `count(*)` is
    /// order-independent, so ordering it would buy nothing and cost a sort.
    ///
    /// `&self`, deliberately: it rides the raw query path (as
    /// [`Self::distinct_values`] does) rather than `execute_emitted`, so it
    /// touches neither the plan cache nor the SQL→batches LRU — a scroll
    /// position change can never evict a chart's cached result.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_step_rows`]: emit failure for an inline/data-less
    /// mark, or [`EngineError::QueryFailed`] if DuckDB rejects the query.
    pub fn step_rows_count(
        &self,
        index: usize,
        audience: RowsAudience,
    ) -> Result<u64, EngineError> {
        let rows_sql = self.step_rows_sql(index, audience)?;
        self.count_rows(index, &rows_sql)
    }

    /// [`Self::step_rows_count`] narrowed to the rows `condition` keeps — the
    /// count a grid sizes its scroll range from while it shows a view of the
    /// step.
    ///
    /// **A view is an argument to the read, not state.** Nothing about the
    /// session changes: no selection is published, no parameter moves, and
    /// the next read without a condition, or a chart drawn from the same step,
    /// sees every row it saw before.
    ///
    /// `condition` is any SQL condition, used as written, under the rule `arc`
    /// records a condition by: DuckDB must parse `SELECT 1 WHERE <condition>`
    /// as exactly one statement, or the condition is refused before anything
    /// holding it reaches the connection.
    ///
    /// # Errors
    ///
    /// [`EngineError::ConditionRefused`] for a condition that fails that rule;
    /// otherwise as [`Self::step_rows_count`], including DuckDB's own
    /// [`EngineError::QueryFailed`] for a condition that is one statement but
    /// does not bind to the step's columns.
    pub fn step_rows_count_where(
        &self,
        index: usize,
        audience: RowsAudience,
        condition: &str,
    ) -> Result<u64, EngineError> {
        let view = RowsView {
            condition: Some(condition.to_string()),
            order: None,
        };
        self.step_rows_count_view(index, audience, &view)
    }

    /// [`Self::step_rows_count`] under `view`: the rows its condition keeps.
    /// The order does not change a count, but it is still held to its rule and
    /// bound against the step's columns, so a view refuses the same way
    /// whichever read it is handed to: an order the window read would refuse —
    /// a column the step does not have, or `ALL` — is DuckDB's error here
    /// too (`an_order_naming_a_missing_column_is_refused_by_the_count` in
    /// `crates/brightfield-engine/tests/rows_under_view.rs`).
    ///
    /// # Errors
    ///
    /// As [`Self::step_rows_count_where`], plus [`EngineError::OrderRefused`],
    /// and DuckDB's own [`EngineError::QueryFailed`] for an order that does not
    /// bind.
    pub fn step_rows_count_view(
        &self,
        index: usize,
        audience: RowsAudience,
        view: &RowsView,
    ) -> Result<u64, EngineError> {
        if let Some(order) = &view.order {
            gate_order(order)?;
        }
        let rows_sql = self.step_rows_sql_view(index, audience, view)?;
        if view.order.is_some() {
            // The read the grid pages with, at no rows: bound and planned
            // exactly as a window is, so an order the window read refuses
            // (`ALL`, which DuckDB takes alone but not before the tie-break
            // positions) is refused here too, and the check and the read
            // cannot disagree.
            let probe = self.window_view_sql(index, 0, 0, audience, view)?;
            self.query_arrow_raw(&probe).map_err(|e| {
                self.classify_query_failure(index, &self.mark_kind_at(index), probe.clone(), e)
            })?;
        }
        self.count_rows(index, &rows_sql)
    }

    /// The emitted rows SQL for a mark's step, narrowed to the rows
    /// `condition` keeps.
    ///
    /// # The rule a condition is held to
    ///
    /// The duckdb crate's `prepare` runs every statement in its text before
    /// the last, so a condition carrying `; CREATE TABLE …` would run that
    /// statement on this session's connection. [`crate::condition_statement_count`]
    /// counts `SELECT 1 WHERE <condition>` with DuckDB's own parser — the probe
    /// `arc` counts before it records a condition — and a count of one is
    /// composed while any other is refused, as
    /// `a_condition_carrying_a_second_statement_is_refused_and_runs_nothing` in
    /// `crates/brightfield-engine/tests/rows_under_condition.rs` reads. The
    /// grid's read and `arc`'s record therefore refuse by one rule.
    ///
    /// The probe, not the composed query, is what is counted, because the
    /// probe is the text `arc` counts: the composed query's count depends on
    /// this function's own text around the condition, and a rule stated over
    /// it would be a second rule for Save and the grid to disagree by. The
    /// probe's parentheses also matter: `SELECT 1 WHERE` opens none, so a
    /// condition that closes the ones composed around it below — to end the
    /// read's statement and balance a statement of its own after it — does not
    /// parse as a probe and is refused.
    ///
    /// # Why the condition sits on a line of its own, in parentheses
    ///
    /// A condition may end in a `--` comment, `house_age > 40 -- note`. Written
    /// inline, the comment would run to the end of the query and swallow what
    /// the caller wraps after it — the `LIMIT` and `OFFSET` of a window — so
    /// the first 1,000-row page would hold the 3,402 rows that condition keeps,
    /// as `a_trailing_comment_swallows_neither_the_limit_nor_the_offset` in
    /// `crates/brightfield-engine/tests/rows_under_condition.rs` measures when
    /// the condition is written inline. The newline after the
    /// condition ends the comment. The parentheses keep it a condition: text
    /// that continues a query instead, `true UNION ALL SELECT …`, is a syntax
    /// error inside them rather than rows from somewhere else.
    fn step_rows_sql_where(
        &self,
        index: usize,
        audience: RowsAudience,
        condition: &str,
    ) -> Result<String, EngineError> {
        gate_condition(condition)?;
        let rows_sql = self.step_rows_sql(index, audience)?;
        Ok(format!(
            "SELECT * FROM ({rows_sql}) AS bf_step_rows_where WHERE (\n{condition}\n)"
        ))
    }

    /// The emitted rows SQL narrowed by `view`'s condition, if it has one.
    fn step_rows_sql_view(
        &self,
        index: usize,
        audience: RowsAudience,
        view: &RowsView,
    ) -> Result<String, EngineError> {
        match &view.condition {
            Some(condition) => self.step_rows_sql_where(index, audience, condition),
            None => self.step_rows_sql(index, audience),
        }
    }

    /// `count(*)` over `rows_sql`, for the mark at `index` — the body both
    /// [`Self::step_rows_count`] and [`Self::step_rows_count_where`] run.
    fn count_rows(&self, index: usize, rows_sql: &str) -> Result<u64, EngineError> {
        let sql = format!("SELECT count(*) AS n FROM ({rows_sql}) AS bf_step_rows");
        let batches = self.query_arrow_raw(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })?;
        let count = batches
            .first()
            .filter(|b| b.num_rows() > 0)
            .and_then(|b| {
                b.column(0)
                    .as_any()
                    .downcast_ref::<duckdb::arrow::array::Int64Array>()
                    .map(|a| a.value(0))
            })
            .unwrap_or(0);
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// A WINDOW of a mark's step rows — `ORDER BY ALL LIMIT limit OFFSET
    /// offset` wrapped around the identical emitted rows SQL
    /// [`Self::execute_step_rows`] executes, under the same live
    /// `param_state` / `selection_state`.
    ///
    /// This is the visible-window read a virtualised grid scrolls with: the
    /// window bound goes into the SQL, DuckDB materialises only the window,
    /// and the client never holds more than `limit` rows — the client-side
    /// alternative (materialise the result set, scroll it in memory) is the
    /// architecture this seam exists to reject. Because the inner SQL comes
    /// from the one emission path, a windowed read can never see a row set the
    /// chart's query would not.
    ///
    /// # Why this read orders (`ORDER BY ALL`)
    ///
    /// `LIMIT`/`OFFSET` windows are only coherent over a total order, and the
    /// step's own materialisation order is not one: DuckDB preserves insertion
    /// order per execution, but a view body containing order-unstable
    /// operators (`GROUP BY`, hash joins, `DISTINCT`) may hand back a
    /// different permutation on every execution. Unordered windows over such
    /// a step tear — adjacent pages duplicate and lose rows, and re-reading
    /// the same window returns different rows. So the windowed read — alone;
    /// [`Self::step_rows_count`] needs no order — wraps the emitted rows
    /// query in `ORDER BY ALL`: every emitted column, left to right, a
    /// deterministic total order over the step's own schema. Rows that are
    /// full duplicates across every column stay mutually interchangeable
    /// under that order, which is harmless here: any permutation of
    /// identical rows yields byte-identical windows.
    ///
    /// A session told its rows have an order of their own
    /// ([`Self::set_stored_row_order`]) pages by each row's place in the source
    /// instead, which is as total an order.
    ///
    /// The order makes a deep offset cost an ordered scan of the prefix on
    /// every read. That cost is carried on the same terms as this read being
    /// synchronous at all (the posture the [`coordinator`] module note
    /// records): a known item for the later materialisation layer, not this
    /// wrap's to fix.
    ///
    /// `&self` for the reason [`Self::step_rows_count`] is: the raw query
    /// path, no cache traffic.
    ///
    /// # Errors
    ///
    /// As [`Self::step_rows_count`].
    ///
    /// [`coordinator`]: crate::coordinator
    pub fn execute_step_rows_window(
        &self,
        index: usize,
        offset: u64,
        limit: u64,
        audience: RowsAudience,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        let rows_sql = self.step_rows_sql(index, audience)?;
        self.window_rows(index, &rows_sql, offset, limit)
    }

    /// [`Self::execute_step_rows_window`] narrowed to the rows `condition`
    /// keeps — the page a grid shows while it shows a view of the step. The
    /// view changes no state; see [`Self::step_rows_count_where`], whose rule
    /// for `condition` this read shares.
    ///
    /// # Errors
    ///
    /// As [`Self::step_rows_count_where`].
    pub fn execute_step_rows_window_where(
        &self,
        index: usize,
        offset: u64,
        limit: u64,
        audience: RowsAudience,
        condition: &str,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        let view = RowsView {
            condition: Some(condition.to_string()),
            order: None,
        };
        self.execute_step_rows_window_view(index, offset, limit, audience, &view)
    }

    /// [`Self::execute_step_rows_window`] under `view`: its condition narrows
    /// the rows and its order, when set, leads the sort, with the step's columns
    /// after it so that ties between equal keys still fall in one fixed order
    /// and adjacent pages neither repeat nor lose a row.
    ///
    /// # Errors
    ///
    /// As [`Self::step_rows_count_view`].
    pub fn execute_step_rows_window_view(
        &self,
        index: usize,
        offset: u64,
        limit: u64,
        audience: RowsAudience,
        view: &RowsView,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        let sql = self.window_view_sql(index, offset, limit, audience, view)?;
        self.query_arrow_raw(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })
    }

    /// The SQL [`Self::execute_step_rows_window_view`] runs for the same
    /// arguments, for a reader on another connection
    /// ([`Self::region_reader`]) to run off the UI thread: the grid reads the
    /// window ahead of a scroll this way, so the frame does not wait on it.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_step_rows_window_view`], short of running the page.
    pub fn step_rows_window_view_sql(
        &self,
        index: usize,
        offset: u64,
        limit: u64,
        audience: RowsAudience,
        view: &RowsView,
    ) -> Result<String, EngineError> {
        self.window_view_sql(index, offset, limit, audience, view)
    }

    /// The SQL of the window `view` reads: the page, ordered.
    fn window_view_sql(
        &self,
        index: usize,
        offset: u64,
        limit: u64,
        audience: RowsAudience,
        view: &RowsView,
    ) -> Result<String, EngineError> {
        if let Some(order) = &view.order {
            gate_order(order)?;
        }
        let rows_sql = self.step_rows_sql_view(index, audience, view)?;
        let Some(order) = &view.order else {
            // The stored order numbers the rows beneath the condition, where a
            // star would read the number as one more column.
            if self.stored_row_order && view.condition.as_deref().is_some_and(condition_has_star) {
                return Ok(unordered_window_sql(&rows_sql, offset, limit));
            }
            return Ok(self.own_order_window_sql(index, &rows_sql, offset, limit));
        };
        // DuckDB rejects `ALL` after an order list, so the tie-break lists
        // the step's columns by position instead, giving the same total order
        // `ORDER BY ALL` does. The order sits on lines of its own so a
        // trailing `--` comment ends before what follows it, and has no
        // parentheses because a direction (`DESC`) is not an expression.
        let described = format!("SELECT count(*) FROM (DESCRIBE SELECT * FROM ({rows_sql}))");
        let width: i64 = self
            .conn
            .query_row(&described, [], |r| r.get(0))
            .map_err(|e| {
                self.classify_query_failure(index, &self.mark_kind_at(index), described.clone(), e)
            })?;
        Ok(ordered_window_sql(&rows_sql, order, width, offset, limit))
    }

    /// The distinct columns `condition` names, in order of first appearance,
    /// as DuckDB's own parser reads them (`json_serialize_sql` over
    /// `SELECT 1 FROM t WHERE <condition>`).
    ///
    /// # Errors
    ///
    /// [`EngineError::ConditionRefused`] as the reads refuse it.
    ///
    /// Columns referenced inside a subquery are reported too.
    pub fn condition_columns(&self, condition: &str) -> Result<Vec<String>, EngineError> {
        gate_condition(condition)?;
        self.parsed_columns(&format!("SELECT 1 FROM t WHERE {condition}"))
            .map_err(|message| EngineError::ConditionRefused {
                condition: condition.to_string(),
                refusal: error::ConditionRefusal::Unparseable { message },
            })
    }

    /// The distinct full `COLUMN_REF` segment paths `condition` names (e.g.
    /// `["category", "margin"]` for `category.margin > 10`), in order of first
    /// appearance, as DuckDB's own parser reads them.
    ///
    /// # Errors
    ///
    /// [`EngineError::ConditionRefused`] as the reads refuse it.
    pub fn condition_column_paths(&self, condition: &str) -> Result<Vec<Vec<String>>, EngineError> {
        gate_condition(condition)?;
        let tree = serialized_sql(&self.conn, &format!("SELECT 1 FROM t WHERE {condition}"))
            .map_err(|message| EngineError::ConditionRefused {
                condition: condition.to_string(),
                refusal: error::ConditionRefusal::Unparseable { message },
            })?;
        let mut out = Vec::new();
        crate::sql_gate::collect_column_ref_paths(&tree, &mut out);
        Ok(out)
    }

    /// [`Self::condition_columns`] for an order
    /// (`SELECT 1 FROM t ORDER BY <order>`).
    ///
    /// # Errors
    ///
    /// [`EngineError::OrderRefused`] as the reads refuse it.
    ///
    /// Columns referenced inside a subquery are reported too.
    pub fn order_columns(&self, order: &str) -> Result<Vec<String>, EngineError> {
        gate_order(order)?;
        self.parsed_columns(&format!("SELECT 1 FROM t ORDER BY {order}"))
            .map_err(|message| EngineError::OrderRefused {
                order: order.to_string(),
                refusal: error::ConditionRefusal::Unparseable { message },
            })
    }

    /// The column names `sql`'s parse tree references, distinct, in order of
    /// first appearance. `sql` must already have passed the one-statement gate.
    fn parsed_columns(&self, sql: &str) -> Result<Vec<String>, String> {
        let tree = serialized_sql(&self.conn, sql)?;
        let mut out = Vec::new();
        collect_column_refs(&tree, &mut out);
        Ok(out)
    }

    /// The value of `column` in row `row` (counting from 0) of the step under
    /// `view`, as the text of a SQL literal that equals it.
    ///
    /// The row is the one a window under the same view shows at that position:
    /// the read is `OFFSET row LIMIT 1` through the same ordered SQL.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_step_rows_window_view`]; a `column` the step does
    /// not have is DuckDB's own [`EngineError::QueryFailed`]. A `row` past the
    /// end of the view is [`EngineError::NoSuchRow`], so it is not read as a
    /// NULL cell, as `a_row_past_the_end_is_not_a_null_cell` in
    /// `crates/brightfield-engine/tests/rows_under_view.rs` reads.
    pub fn cell_literal(
        &self,
        index: usize,
        audience: RowsAudience,
        view: &RowsView,
        row: u64,
        column: &str,
    ) -> Result<CellLiteral, EngineError> {
        use duckdb::arrow::array::{
            Array, BooleanArray, Float32Array, Float64Array, Int16Array, Int32Array, Int64Array,
            Int8Array, StringArray, UInt16Array, UInt32Array, UInt64Array, UInt8Array,
        };
        use duckdb::arrow::datatypes::{DataType, TimeUnit};
        let window = self.window_view_sql(index, row, 1, audience, view)?;
        let quoted = column.replace('"', "\"\"");
        let sql = format!(
            "SELECT \"{quoted}\", CAST(\"{quoted}\" AS VARCHAR) AS bf_cell_text \
             FROM ({window}) AS bf_cell"
        );
        let batches = self.query_arrow_raw(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })?;
        let Some(batch) = batches.iter().find(|b| b.num_rows() > 0) else {
            return Err(EngineError::NoSuchRow { row });
        };
        let value = batch.column(0);
        if value.is_null(0) {
            return Ok(CellLiteral::Null);
        }
        let text = batch
            .column(1)
            .as_any()
            .downcast_ref::<StringArray>()
            .map(|a| a.value(0).to_string())
            .unwrap_or_default();
        let quote = |t: &str| format!("'{}'", t.replace('\'', "''"));
        macro_rules! shown {
            ($t:ty) => {
                value
                    .as_any()
                    .downcast_ref::<$t>()
                    .map(|a| a.value(0).to_string())
            };
        }
        let literal = match value.data_type() {
            DataType::Int8 => shown!(Int8Array),
            DataType::Int16 => shown!(Int16Array),
            DataType::Int32 => shown!(Int32Array),
            DataType::Int64 => shown!(Int64Array),
            DataType::UInt8 => shown!(UInt8Array),
            DataType::UInt16 => shown!(UInt16Array),
            DataType::UInt32 => shown!(UInt32Array),
            DataType::UInt64 => shown!(UInt64Array),
            DataType::Boolean => shown!(BooleanArray),
            DataType::Float32 | DataType::Float64 => {
                let f = match value.data_type() {
                    DataType::Float32 => value
                        .as_any()
                        .downcast_ref::<Float32Array>()
                        .map(|a| f64::from(a.value(0))),
                    _ => value
                        .as_any()
                        .downcast_ref::<Float64Array>()
                        .map(|a| a.value(0)),
                };
                f.map(|f| {
                    if f.is_finite() && f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
                        // A whole number below 2^53 as its digits: DuckDB
                        // reads them as an integer that compares equal to
                        // the double exactly, and `house_age = 28` reads as
                        // the analyst would write it where `2.8e1` would not.
                        let whole = f as i64;
                        whole.to_string()
                    } else if f.is_finite() {
                        // Exponent form: DuckDB reads a literal with an
                        // exponent as a DOUBLE, where plain digits with a
                        // point read as a DECIMAL that rounds a tiny or huge
                        // value. The text is Rust's shortest one that parses
                        // back to the same float; for an f32 widened to f64
                        // that is the widened value the column holds.
                        format!("{f:e}")
                    } else {
                        format!("{}::DOUBLE", quote(&text))
                    }
                })
            }
            DataType::Utf8 => Some(quote(&text)),
            DataType::Date32 | DataType::Date64 => Some(format!("DATE {}", quote(&text))),
            DataType::Timestamp(TimeUnit::Nanosecond, None) => {
                Some(format!("{}::TIMESTAMP_NS", quote(&text)))
            }
            DataType::Timestamp(_, None) => Some(format!("TIMESTAMP {}", quote(&text))),
            DataType::Timestamp(_, Some(_)) => Some(format!("TIMESTAMPTZ {}", quote(&text))),
            _ => None,
        };
        // A type with no literal form of its own is compared by its text.
        Ok(CellLiteral::Value(literal.unwrap_or_else(|| quote(&text))))
    }

    /// Read windows with no order of their own in the order the rows are
    /// stored in, rather than in `ORDER BY ALL`. For a session over a table a
    /// run made: a sort step's order is the order its rows are stored in, and
    /// nothing else says what it was.
    ///
    /// **The caller vouches for the source it reads.** Turn this on only while
    /// reading a mark whose source hands its rows back in the same order when
    /// read again: a file, the session's copy of one, or a projection of
    /// either. A source that groups or joins can hand them back in another
    /// order, and its pages would then repeat and lose rows.
    pub fn set_stored_row_order(&mut self, stored: bool) {
        self.stored_row_order = stored;
    }

    /// Whether [`Self::set_stored_row_order`] is on.
    #[must_use]
    pub const fn stored_row_order(&self) -> bool {
        self.stored_row_order
    }

    /// The SQL of a window over `rows_sql`, the rows of the mark at `index`,
    /// when the view gives no order: in stored order where
    /// [`Self::set_stored_row_order`] asks for it, and in `ORDER BY ALL`
    /// otherwise.
    fn own_order_window_sql(
        &self,
        index: usize,
        rows_sql: &str,
        offset: u64,
        limit: u64,
    ) -> String {
        if self.stored_row_order {
            if let Some(source) = rows_source(&self.spec, index, Some(&self.param_state)) {
                return stored_order_window_sql(rows_sql, source, offset, limit);
            }
        }
        unordered_window_sql(rows_sql, offset, limit)
    }

    /// The window of `rows_sql` at `offset`, for the mark at `index`: the read
    /// of a window with no order given. A window under a [`RowsView`] builds
    /// its SQL in [`Self::window_view_sql`], which shares
    /// [`Self::own_order_window_sql`] for the case without an order.
    fn window_rows(
        &self,
        index: usize,
        rows_sql: &str,
        offset: u64,
        limit: u64,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        let sql = self.own_order_window_sql(index, rows_sql, offset, limit);
        self.query_arrow_raw(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })
    }

    /// **The nearest drawn row to a point on a mark**, as at most one row of
    /// the columns `probe` asked for.
    ///
    /// Wrapped around the same emitted rows SQL [`Self::execute_step_rows`]
    /// runs at [`RowsAudience::Plot`], so the row this hands back is one the
    /// mark is *currently drawing*: the static `data.filter` and the live
    /// selection predicate are both already inside `rows_sql`, and a brush
    /// that has narrowed the mark has narrowed what can be found here. See
    /// [`crate::nearest`] for the wrap's shape and for why the distance is
    /// measured in pixels.
    ///
    /// # Why [`RowsAudience::Plot`] and not [`RowsAudience::Reader`]
    ///
    /// A hover names the dot under the pointer, so it has to search the row
    /// set the mark DREW, and `Plot` is the audience whose `WHERE` is
    /// byte-identical to the one `emit_query` compiled for that mark. Under
    /// `select: crossfilter` a plot is not filtered by the clause it published
    /// itself, so brushing a plot and then hovering it leaves the dots outside
    /// the brush on screen; a read asking as `Reader` would apply that clause
    /// and come back empty over a dot the user can see, or name a farther row
    /// that survived it. The grid pane and the status band ask as
    /// `Reader` because they draw no mark and publish no clause — see the
    /// enum. Held by
    /// `a_hover_reads_what_its_own_brushed_plot_still_draws`.
    ///
    /// # Why this is not [`Self::execute_step_rows`] with a filter
    ///
    /// Two reasons, and the second is the load-bearing one. The row set is
    /// bounded in DuckDB rather than in the caller, so the client never holds
    /// more than the one row — a hover over a ten-million-row step reads one
    /// row, not ten million. And this read is **uncached** ([`Self::execute_uncached`]):
    /// a pointer resting at a new pixel is a new query string each time, so
    /// caching them would evict the chart's own results to store answers
    /// nobody asks twice.
    ///
    /// The read raises [`Self::duckdb_execute_count`] even so, because it *is*
    /// a DuckDB execute and a counter that skipped it would report a hover as
    /// free — `a_hover_read_raises_the_execute_count_without_touching_the_cache`.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_step_rows`]: emit failure for an inline or
    /// data-less mark, or [`EngineError::QueryFailed`] if DuckDB rejects the
    /// query. A probe that cannot be expressed — a degenerate axis, an empty
    /// column list; see [`nearest::nearest_row_sql`] — is not an error and
    /// comes back as a read that found no row.
    pub fn nearest_row(
        &mut self,
        index: usize,
        probe: &nearest::NearestProbe,
    ) -> Result<nearest::NearestRead, EngineError> {
        let rows_sql = self.drawn_rows_sql(index)?;
        let Some(rows_sql) = self.apply_mark_filter_sql(index, rows_sql) else {
            return Ok(nearest::NearestRead::default());
        };
        let Some(sql) = nearest::nearest_row_sql(&rows_sql, probe) else {
            return Ok(nearest::NearestRead::default());
        };
        let batches = self.execute_uncached(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })?;
        Ok(read_nearest(&batches, probe))
    }

    /// The rows the mark at `index` draws, before any sample: its source's rows
    /// under its filter and selection, or, where a channel is computed, the
    /// rows of the mark's own query, which hold the computed columns.
    fn drawn_rows_sql(&self, index: usize) -> Result<String, EngineError> {
        let computes = collect_marks(&self.spec).get(index).is_some_and(|mark| {
            mark.options.values().any(|value| {
                matches!(
                    value,
                    brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::Transform(_))
                )
            })
        });
        if !computes {
            return self.step_rows_sql(index, RowsAudience::Plot);
        }
        let selections = self.selection_predicates_for_emit();
        brightfield_sql::emit::emit_query_keyed(
            &self.spec,
            index,
            Some(&self.param_state),
            Some(selections.as_slice()),
            &self.navigation_passes(index),
            None,
            &self.source_facts,
        )
        .map(|query| query.sql)
        .map_err(|cause| EngineError::EmitFailed { cause })
    }

    /// Narrow `rows_sql` to the rows passing the mark's own `filter:` option
    /// under Observable Plot truthiness, for pointer hover reads. Returns
    /// `None` when the filter column/expression cannot be evaluated over
    /// `rows_sql` (such as a missing column), so hover fails closed instead of
    /// reading hidden rows.
    fn apply_mark_filter_sql(&self, index: usize, rows_sql: String) -> Option<String> {
        let mark = collect_marks(&self.spec).get(index).copied()?;
        let Some(filter) = brightfield_spec::layout::resolve_mark_filter(mark) else {
            return Some(rows_sql);
        };
        let filter_expr = match filter {
            brightfield_spec::layout::MarkFilter::Column(col) => {
                format!("\"{}\"", col.replace('"', "\"\""))
            }
            brightfield_spec::layout::MarkFilter::Expression(expr) => {
                let interpolated = brightfield_sql::emit::interpolate_sql(&expr, &self.param_state);
                format!("({interpolated})")
            }
        };
        let probe_sql = format!("SELECT ({filter_expr}) AS __bf_f FROM ({rows_sql}) AS _f LIMIT 0");
        let mut stmt = self.conn.prepare(&probe_sql).ok()?;
        let arrow = stmt.query_arrow([]).ok()?;
        let schema = arrow.get_schema();
        let data_type = schema.field(0).data_type();
        let predicate = mark_filter_truthiness_sql(&filter_expr, data_type);
        Some(format!(
            "SELECT * FROM ({rows_sql}) AS _mf WHERE {predicate}"
        ))
    }

    /// **The histogram bin under a point on a binned rect mark**: its low and
    /// high edges, step, count, source column, and (for a stacked histogram)
    /// its group category.
    ///
    /// Wraps the mark's own emitted aggregation SQL,
    /// so the static `data.filter`, live crossfilter selection, parameters and
    /// navigation extents match the bars drawn on screen. Runs uncached through
    /// [`Self::execute_uncached`], raising [`Self::duckdb_execute_count`]
    /// without touching `sql_cache`, for the same reason [`Self::nearest_row`]
    /// does.
    ///
    /// Returns `Ok(None)` when the mark at `index` is not a binned rect, when
    /// the probe is not expressible (non-finite or negative count coordinate),
    /// or when no drawn bar covers the pointer.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::EmitFailed`] if the mark's query cannot be
    /// emitted, or [`EngineError::QueryFailed`] if DuckDB rejects the query.
    pub fn bin_at(
        &mut self,
        index: usize,
        probe: &nearest::BinProbe,
    ) -> Result<Option<nearest::BinRead>, EngineError> {
        let Some(bars) = collect_marks(&self.spec).get(index).and_then(|mark| {
            let Some(MarkData::From { source, .. }) = &mark.data else {
                return None;
            };
            binned_rect(mark, self.table_read(source), &self.source_facts.dates)
        }) else {
            return Ok(None);
        };
        let bins_sql = self.emitted_sql_for_mark(index)?;
        let columns = nearest::BinColumns {
            low: &bars.low,
            count: &bars.count,
            group: bars.group.as_ref().map(|(column, _)| column.as_str()),
            is_date: bars.is_date,
        };
        let Some(sql) = nearest::bin_at_sql(&bins_sql, bars.axis, &columns, probe) else {
            return Ok(None);
        };
        let batches = self.execute_uncached(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })?;
        Ok(read_bin(
            &batches,
            bars.of,
            bars.group.map(|(_, label)| label),
        ))
    }

    /// **The rows of `table` that matched no shape**: those whose `key` is
    /// null, counted over the whole table, with up to five of the values of
    /// `source_column`, the analyst's own column, that they hold. See
    /// [`Unmatched`] for the order.
    ///
    /// No selection, filter or sample applies: this says how much of the
    /// table its join covers, not what the page has picked
    /// (`the_note_ignores_a_brush`). Read from DuckDB directly and uncached,
    /// as [`Self::distinct_values`] is.
    ///
    /// # Errors
    ///
    /// [`EngineError::UnmatchedFailed`] when DuckDB refuses the read, such as
    /// for a table or column that is not there. The session stays usable.
    pub fn unmatched(
        &self,
        table: &str,
        key: &str,
        source_column: &str,
    ) -> Result<Unmatched, EngineError> {
        use duckdb::arrow::array::{Array, Int64Array, StringArray};
        use duckdb::arrow::compute::cast;
        use duckdb::arrow::datatypes::DataType;
        let fail = |reason: String| EngineError::UnmatchedFailed {
            table: table.to_string(),
            reason,
        };
        let col = format!("CAST(\"{}\" AS VARCHAR)", escape_ident(source_column));
        let sql = format!(
            "SELECT value, n, CAST(sum(n) OVER () AS BIGINT) AS total FROM ( \
             SELECT CASE WHEN trim({col}) = '' THEN NULL ELSE {col} END AS value, \
             count(*) AS n FROM \"{table}\" WHERE \"{key}\" IS NULL GROUP BY 1 \
             ) ORDER BY n DESC, value NULLS LAST LIMIT {UNMATCHED_TOP}",
            table = escape_ident(table),
            key = escape_ident(key),
        );
        let batches = self
            .query_arrow_raw(&sql)
            .map_err(|e| fail(e.to_string()))?;
        let mut out = Unmatched::default();
        for batch in &batches {
            let column = |i: usize, to: &DataType| {
                cast(batch.column(i), to).map_err(|e| fail(e.to_string()))
            };
            let values = column(0, &DataType::Utf8)?;
            let counts = column(1, &DataType::Int64)?;
            let totals = column(2, &DataType::Int64)?;
            let (Some(values), Some(counts), Some(totals)) = (
                values.as_any().downcast_ref::<StringArray>(),
                counts.as_any().downcast_ref::<Int64Array>(),
                totals.as_any().downcast_ref::<Int64Array>(),
            ) else {
                return Err(fail("the counts did not read as numbers".to_string()));
            };
            for row in 0..batch.num_rows() {
                let value = if values.is_null(row) {
                    UNMATCHED_BLANK.to_string()
                } else {
                    values.value(row).to_string()
                };
                let n = u64::try_from(counts.value(row)).unwrap_or(0);
                out.rows = u64::try_from(totals.value(row)).unwrap_or(0);
                out.top.push((value, n));
            }
        }
        Ok(out)
    }

    /// Compile an input widget's `filterBy` selection into a SQL WHERE predicate
    /// string, respecting crossfilter self-exclusion for `self_source`. Returns
    /// `None` when no `filterBy` is set or the selection holds no active clauses.
    #[must_use]
    pub fn compiled_filter_sql(
        &self,
        filter_by: Option<&str>,
        self_source: &str,
    ) -> Option<String> {
        let name = filter_by?;
        let sel = selection_node(&self.spec, name)?;
        let preds: Vec<(String, Predicate)> = self
            .selection_state
            .get(name)
            .map(|contribs| {
                contribs
                    .iter()
                    .map(|(path, pred)| (path.0.clone(), pred.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let compiled = compile_selection(&sel, self_source, &preds);
        match compiled {
            Predicate::True => None,
            other => Some(other.to_string()),
        }
    }

    /// Resolve a `from:` source reference (plain table name or `$param` pointing
    /// to a table name) against the session's current parameter values.
    #[must_use]
    pub fn resolve_source_table<'a>(&'a self, from: &'a str) -> &'a str {
        table_named(from, |name| self.current_params().get(name))
    }

    /// Format a [`TableSource`] into `(sql_from_clause, display_name)`. Plain
    /// names resolve `$param` references and stay quoted as one identifier
    /// (preserving literal dots in table names); qualified paths quote each
    /// segment separately as `"schema"."table"`.
    #[must_use]
    pub fn format_table_source(&self, source: &TableSource) -> (String, String) {
        match source {
            TableSource::Plain(name) => {
                let resolved = self.resolve_source_table(name);
                (
                    format!("\"{}\"", escape_ident(resolved)),
                    resolved.to_string(),
                )
            }
            TableSource::Qualified(parts) => {
                let quoted = parts
                    .iter()
                    .map(|p| format!("\"{}\"", escape_ident(p)))
                    .collect::<Vec<_>>()
                    .join(".");
                (quoted, parts.join("."))
            }
        }
    }

    /// Read the distinct values of `column` in `source`, optionally filtered by
    /// `filter_by` (sparing `self_source` under crossfilter) and unnesting list
    /// columns when `unnest` is true.
    pub fn distinct_values_filtered(
        &self,
        source: &TableSource,
        column: &str,
        filter_by: Option<&str>,
        self_source: &str,
        cap: usize,
        unnest: bool,
    ) -> Result<DistinctValues, EngineError> {
        let (src_sql, resolved_source) = self.format_table_source(source);
        let fail = |reason: String| EngineError::DistinctFailed {
            source_name: resolved_source.clone(),
            column: column.to_string(),
            reason,
        };
        let col = escape_ident(column);
        let filter_sql = self.compiled_filter_sql(filter_by, self_source);
        let limit = cap.saturating_add(1);
        let sql = if unnest {
            match filter_sql {
                Some(ref where_clause) => format!(
                    "SELECT DISTINCT __bf_val AS value FROM \
                     (SELECT unnest(\"{col}\") AS __bf_val FROM {src_sql} WHERE ({where_clause})) \
                     WHERE __bf_val IS NOT NULL ORDER BY value LIMIT {limit}"
                ),
                None => format!(
                    "SELECT DISTINCT __bf_val AS value FROM \
                     (SELECT unnest(\"{col}\") AS __bf_val FROM {src_sql}) \
                     WHERE __bf_val IS NOT NULL ORDER BY value LIMIT {limit}"
                ),
            }
        } else {
            match filter_sql {
                Some(ref where_clause) => format!(
                    "SELECT DISTINCT \"{col}\" AS value FROM {src_sql} \
                     WHERE \"{col}\" IS NOT NULL AND ({where_clause}) \
                     ORDER BY value LIMIT {limit}"
                ),
                None => format!(
                    "SELECT DISTINCT \"{col}\" AS value FROM {src_sql} \
                     WHERE \"{col}\" IS NOT NULL ORDER BY value LIMIT {limit}"
                ),
            }
        };
        let batches = self
            .query_arrow_raw(&sql)
            .map_err(|e| fail(e.to_string()))?;
        let mut values: Vec<SpecValue> = Vec::new();
        for batch in &batches {
            let array = batch.column(0);
            for row in 0..batch.num_rows() {
                match spec_value_at(array.as_ref(), row) {
                    Some(v) => values.push(v),
                    None => {
                        return Err(fail(format!(
                            "unsupported column type {:?} for input-widget options",
                            array.data_type()
                        )))
                    }
                }
            }
        }
        let truncated = values.len() > cap;
        if truncated {
            values.truncate(cap);
        }
        Ok(DistinctValues { values, truncated })
    }

    /// Compile `filter_by` into a SQL WHERE predicate excluding `self_source`
    /// regardless of selection resolution (used by `input: table` so a table
    /// sharing an `intersect` selection for `as:` and `filterBy:` does not
    /// filter itself on its own hover row).
    #[must_use]
    pub fn compiled_filter_sql_excluding_self(
        &self,
        filter_by: Option<&str>,
        self_source: &str,
    ) -> Option<String> {
        let name = filter_by?;
        let sel = selection_node(&self.spec, name)?;
        let preds: Vec<(String, Predicate)> = self
            .selection_state
            .get(name)
            .map(|contribs| {
                contribs
                    .iter()
                    .filter(|(path, _)| path.0 != self_source)
                    .map(|(path, pred)| (path.0.clone(), pred.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let compiled = compile_selection(&sel, self_source, &preds);
        match compiled {
            Predicate::True => None,
            other => Some(other.to_string()),
        }
    }

    /// Whether `value` still occurs in `column` of `source` under the effective
    /// `filter_by` predicate (sparing `self_source` under crossfilter), used to
    /// verify truncated menus do not retract a valid choice sorted past the cap.
    pub fn value_exists_filtered(
        &self,
        source: &TableSource,
        column: &str,
        filter_by: Option<&str>,
        self_source: &str,
        value: &SpecValue,
        unnest: bool,
    ) -> Result<bool, EngineError> {
        let (src_sql, resolved_source) = self.format_table_source(source);
        let col = escape_ident(column);
        let literal = match value {
            SpecValue::String(s) => ScalarValue::Text(s.clone()).to_sql_literal(),
            SpecValue::Integer(i) => ScalarValue::Int(*i).to_sql_literal(),
            SpecValue::Float(f) if f.is_finite() => ScalarValue::Float(*f).to_sql_literal(),
            SpecValue::Bool(b) => ScalarValue::Bool(*b).to_sql_literal(),
            _ => return Ok(false),
        };
        let filter_sql = self.compiled_filter_sql(filter_by, self_source);
        let sql = if unnest {
            match filter_sql {
                Some(ref where_clause) => format!(
                    "SELECT 1 FROM (SELECT unnest(\"{col}\") AS __bf_val FROM {src_sql} \
                     WHERE ({where_clause})) WHERE __bf_val = {literal} LIMIT 1"
                ),
                None => format!(
                    "SELECT 1 FROM (SELECT unnest(\"{col}\") AS __bf_val FROM {src_sql}) \
                     WHERE __bf_val = {literal} LIMIT 1"
                ),
            }
        } else {
            match filter_sql {
                Some(ref where_clause) => format!(
                    "SELECT 1 FROM {src_sql} WHERE \"{col}\" = {literal} \
                     AND ({where_clause}) LIMIT 1"
                ),
                None => format!("SELECT 1 FROM {src_sql} WHERE \"{col}\" = {literal} LIMIT 1"),
            }
        };
        let batches = self
            .query_arrow_raw(&sql)
            .map_err(|e| EngineError::DistinctFailed {
                source_name: resolved_source,
                column: column.to_string(),
                reason: e.to_string(),
            })?;
        Ok(batches.iter().any(|b| b.num_rows() > 0))
    }

    /// Read the numeric `(min, max)` of `column` in `source`, optionally
    /// filtered by `filter_by` (sparing `self_source` under crossfilter).
    /// Returns `Ok(None)` when the filtered column has no non-null values.
    /// Results are cached per `(source_sql, column, compiled_filter)` on this
    /// session (`column_min_max_cache_skips_repeat_scans_during_slider_drag`).
    pub fn column_min_max(
        &self,
        source: &TableSource,
        column: &str,
        filter_by: Option<&str>,
        self_source: &str,
    ) -> Result<Option<(f64, f64)>, EngineError> {
        use duckdb::arrow::array::{Array, Float64Array};
        let (src_sql, resolved_source) = self.format_table_source(source);
        let filter_sql = self.compiled_filter_sql(filter_by, self_source);
        let cache_key = (src_sql.clone(), column.to_string(), filter_sql.clone());
        if let Some(cached) = self.column_min_max_cache.borrow().get(&cache_key).copied() {
            return Ok(cached);
        }
        let col = escape_ident(column);
        let sql = match filter_sql {
            Some(ref where_clause) => format!(
                "SELECT CAST(MIN(\"{col}\") AS DOUBLE) AS lo, \
                 CAST(MAX(\"{col}\") AS DOUBLE) AS hi \
                 FROM {src_sql} WHERE ({where_clause})"
            ),
            None => format!(
                "SELECT CAST(MIN(\"{col}\") AS DOUBLE) AS lo, \
                 CAST(MAX(\"{col}\") AS DOUBLE) AS hi \
                 FROM {src_sql}"
            ),
        };
        let batches = self
            .query_arrow_raw(&sql)
            .map_err(|e| EngineError::DistinctFailed {
                source_name: resolved_source,
                column: column.to_string(),
                reason: e.to_string(),
            })?;
        let mut result = None;
        for batch in &batches {
            if batch.num_rows() == 0 {
                continue;
            }
            let lo_col = batch.column(0).as_any().downcast_ref::<Float64Array>();
            let hi_col = batch.column(1).as_any().downcast_ref::<Float64Array>();
            if let (Some(lo), Some(hi)) = (lo_col, hi_col) {
                if !lo.is_null(0) && !hi.is_null(0) {
                    let a = lo.value(0);
                    let b = hi.value(0);
                    if a.is_finite() && b.is_finite() {
                        result = Some((a, b));
                        break;
                    }
                }
            }
        }
        self.column_min_max_cache
            .borrow_mut()
            .insert(cache_key, result);
        Ok(result)
    }

    /// Whether `source` has a stable natural scan order according to DuckDB's
    /// own `EXPLAIN (FORMAT JSON)` plan, so `row_number() OVER ()` preserves
    /// natural insertion order across `LIMIT`/`OFFSET` batches for base tables,
    /// file-backed views (`READ_PARQUET`, `READ_CSV`, `READ_JSON`), and plain
    /// projection/filter views while views containing aggregations, distinct,
    /// joins, set operations, or pivots fall back to `ORDER BY ALL`
    /// (`has_stable_source_order_uses_duckdb_plan`).
    fn has_stable_source_order(&self, source: &TableSource) -> bool {
        let (src_sql, _) = self.format_table_source(source);
        let sql = format!("EXPLAIN (FORMAT JSON) SELECT * FROM {src_sql}");
        let Ok(mut stmt) = self.conn.prepare(&sql) else {
            return false;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) else {
            return false;
        };
        let mut physical_json: Option<String> = None;
        let mut last_json: Option<String> = None;
        for row in rows.flatten() {
            if row.0 == "physical_plan" {
                physical_json = Some(row.1);
                break;
            }
            last_json = Some(row.1);
        }
        let Some(json) = physical_json.or(last_json) else {
            return false;
        };
        let Ok(nodes) = serde_json::from_str::<Vec<serde_json::Value>>(&json) else {
            return false;
        };
        !nodes.is_empty() && nodes.iter().all(explain_plan_has_stable_order)
    }

    /// Query a paged batch of rows and total count for an `input: table` widget,
    /// honouring `filter_by` (excluding `self_source` so a table sharing an
    /// `intersect` selection for `as:` and `filterBy:` does not collapse on its
    /// own hover), column selection, deterministic total ordering across
    /// `LIMIT`/`OFFSET` batches, and optional sorting.
    pub fn table_input_page(
        &self,
        query: &TableInputQuery<'_>,
    ) -> Result<TableInputPage, EngineError> {
        use duckdb::arrow::array::Int64Array;
        let TableInputQuery {
            source,
            columns,
            filter_by,
            self_source,
            sort,
            offset,
            limit,
        } = *query;
        let (src_sql, resolved_source) = self.format_table_source(source);
        let fail = |reason: String| EngineError::DistinctFailed {
            source_name: resolved_source.clone(),
            column: columns
                .and_then(|c| c.first())
                .cloned()
                .unwrap_or_else(|| "*".to_string()),
            reason,
        };
        let filter_sql = self.compiled_filter_sql_excluding_self(filter_by, self_source);
        let where_frag = match filter_sql {
            Some(ref pred) => format!(" WHERE ({pred})"),
            None => String::new(),
        };

        // 1. Filtered total row count.
        let count_sql = format!("SELECT CAST(count(*) AS BIGINT) FROM {src_sql}{where_frag}");
        let count_batches = self
            .query_arrow_raw(&count_sql)
            .map_err(|e| fail(e.to_string()))?;
        let total_rows = count_batches
            .first()
            .filter(|b| b.num_rows() > 0)
            .and_then(|b| b.column(0).as_any().downcast_ref::<Int64Array>())
            .map_or(0, |a| usize::try_from(a.value(0).max(0)).unwrap_or(0));

        // 2. Projection and deterministic total ordering across batches.
        let projection = match columns {
            Some(cols) if !cols.is_empty() => cols
                .iter()
                .map(|c| format!("\"{}\"", escape_ident(c)))
                .collect::<Vec<_>>()
                .join(", "),
            _ => "*".to_string(),
        };
        let base_table = self.has_stable_source_order(source);
        let inner_proj = if projection == "*" {
            "*".to_string()
        } else {
            format!("{projection}, \"__bf_ord\"")
        };
        let data_sql = match sort {
            Some((col, desc)) => {
                let dir = if desc { "DESC" } else { "ASC" };
                let sort_col = escape_ident(col);
                // Determine projected column count for deterministic positional
                // tie-breaking (matching `ordered_window_sql`).
                let ncols = match columns {
                    Some(cols) if !cols.is_empty() => cols.len(),
                    _ => {
                        let probe = format!("SELECT {projection} FROM {src_sql} WHERE FALSE");
                        crate::query_arrow_schema(&self.conn, &probe)
                            .map_err(|e| fail(e.to_string()))?
                            .fields()
                            .len()
                    }
                };
                let ties = (1..=ncols)
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                if base_table {
                    let tie_frag = if ties.is_empty() {
                        "\"__bf_ord\"".to_string()
                    } else {
                        format!("{ties}, \"__bf_ord\"")
                    };
                    format!(
                        "WITH __bf_src AS (SELECT *, row_number() OVER () AS \"__bf_ord\" FROM {src_sql}) \
                         SELECT * EXCLUDE (\"__bf_ord\") FROM (\
                           SELECT {inner_proj} FROM __bf_src{where_frag} \
                           ORDER BY \"{sort_col}\" {dir}, {tie_frag} LIMIT {limit} OFFSET {offset}\
                         )"
                    )
                } else {
                    let tie_frag = if ties.is_empty() {
                        String::new()
                    } else {
                        format!(", {ties}")
                    };
                    format!(
                        "SELECT {projection} FROM {src_sql}{where_frag} \
                         ORDER BY \"{sort_col}\" {dir}{tie_frag} LIMIT {limit} OFFSET {offset}"
                    )
                }
            }
            None if base_table => format!(
                "WITH __bf_src AS (SELECT *, row_number() OVER () AS \"__bf_ord\" FROM {src_sql}) \
                 SELECT * EXCLUDE (\"__bf_ord\") FROM (\
                   SELECT {inner_proj} FROM __bf_src{where_frag} \
                   ORDER BY \"__bf_ord\" LIMIT {limit} OFFSET {offset}\
                 )"
            ),
            None => format!(
                "SELECT {projection} FROM {src_sql}{where_frag} \
                 ORDER BY ALL LIMIT {limit} OFFSET {offset}"
            ),
        };
        // Read the Arrow schema from the prepared statement before collecting
        // batches so zero-row filtered results still report column names and
        // numeric types (verified by `table_input_page_preserves_schema_when_filtered_empty`).
        self.record_scan(&data_sql);
        let (schema, batches) =
            crate::query_arrow_batches(&self.conn, &data_sql).map_err(|e| fail(e.to_string()))?;
        let cols_meta: Vec<TableInputColumn> = schema
            .fields()
            .iter()
            .map(|f| TableInputColumn {
                name: f.name().clone(),
                is_numeric: is_numeric_arrow_type(f.data_type()),
            })
            .collect();

        let mut rows = Vec::new();
        for batch in &batches {
            let ncols = batch.num_columns();
            for r in 0..batch.num_rows() {
                let mut cells = Vec::with_capacity(ncols);
                let mut values = Vec::with_capacity(ncols);
                for c in 0..ncols {
                    let (text, scalar) = table_cell_at(batch.column(c).as_ref(), r);
                    cells.push(text);
                    values.push(scalar);
                }
                rows.push(TableInputRow { cells, values });
            }
        }

        Ok(TableInputPage {
            columns: cols_meta,
            total_rows,
            rows,
        })
    }

    /// The ordered distinct values of `column` in `source_name`, for an
    /// unfiltered data-derived input widget's options. Modeled on
    /// [`Self::profile_sources`]: read-only and non-`&mut`, bypassing the mark
    /// cache (for live `filterBy`-aware refreshes, call
    /// [`Self::distinct_values_filtered`]).
    ///
    /// NULL rows are excluded and the values arrive in `ORDER BY value`
    /// order, each in its native [`SpecValue`] variant (a VARCHAR column
    /// yields `String`s, an integer column `Integer`s — the variant identity
    /// is load-bearing downstream at SQL emit). A column holding more than
    /// `cap` distinct values is truncated to the first `cap` with
    /// `truncated: true` so the caller can warn.
    ///
    /// Errors are per-call and never poison the session: a bad column, a
    /// vanished source, or a column type with no `SpecValue` mapping returns
    /// [`EngineError::DistinctFailed`] and the connection stays usable.
    pub fn distinct_values(
        &self,
        source_name: &str,
        column: &str,
        cap: usize,
    ) -> Result<DistinctValues, EngineError> {
        self.distinct_values_filtered(
            &TableSource::plain(source_name),
            column,
            None,
            "",
            cap,
            false,
        )
    }
}

/// DuckDB SQL predicate matching Observable Plot truthiness for a mark's
/// `filter:` expression of Arrow type `data_type`.
fn mark_filter_truthiness_sql(
    expr: &str,
    data_type: &duckdb::arrow::datatypes::DataType,
) -> String {
    use duckdb::arrow::datatypes::DataType;
    match data_type {
        DataType::Null => "FALSE".to_string(),
        DataType::Boolean => format!("COALESCE(({expr}), FALSE)"),
        t if t.is_integer() => format!("COALESCE(({expr}) != 0, FALSE)"),
        DataType::Float16 | DataType::Float32 | DataType::Float64 => format!(
            "COALESCE(NOT isnan(CAST(({expr}) AS DOUBLE)) AND CAST(({expr}) AS DOUBLE) != 0, FALSE)"
        ),
        DataType::Decimal128(_, _) | DataType::Decimal256(_, _) => {
            format!("COALESCE(({expr}) != 0, FALSE)")
        }
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => {
            format!("COALESCE(CAST(({expr}) AS VARCHAR) != '', FALSE)")
        }
        DataType::Dictionary(_, value_type) => mark_filter_truthiness_sql(expr, value_type),
        _ => format!("({expr}) IS NOT NULL"),
    }
}

/// Recursively check whether the physical operators in a DuckDB
/// `EXPLAIN (FORMAT JSON)` tree preserve scan order (allowing base/file scans,
/// projections, filters, CTEs, ordering, and limits while rejecting
/// aggregations, distinct, joins, set operations, windows, pivots, and unknown
/// operators; verified by `has_stable_source_order_uses_duckdb_plan`).
fn explain_plan_has_stable_order(node: &serde_json::Value) -> bool {
    let Some(name) = node.get("name").and_then(serde_json::Value::as_str) else {
        return false;
    };
    let children = node
        .get("children")
        .and_then(serde_json::Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let stable_self = matches!(
        name,
        "SEQ_SCAN"
            | "TABLE_SCAN"
            | "COLUMN_DATA_SCAN"
            | "EXPRESSION_SCAN"
            | "DUMMY_SCAN"
            | "EMPTY_RESULT"
            | "CHUNK_SCAN"
            | "CTE_SCAN"
            | "PROJECTION"
            | "FILTER"
            | "ORDER_BY"
            | "TOP_N"
            | "LIMIT"
            | "STREAMING_LIMIT"
            | "LIMIT_PERCENT"
            | "CTE"
    ) || (children.is_empty()
        && (name.starts_with("READ_") || name.ends_with("_SCAN")));
    if !stable_self {
        return false;
    }
    children.iter().all(explain_plan_has_stable_order)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::parse_and_analyse;
    use crate::Engine;

    // --- the hover read's batch does not outlive the read ---

    /// **The hover's own query keeps no batch alive once it has been read.**
    ///
    /// The row-count assertions elsewhere say the read hands back one row.
    /// They say nothing about *lifetime*: a session that filed the batch away
    /// on the way past would return the same one row and go on holding every
    /// row DuckDB materialised, which is the client-side copy this seam exists
    /// to reject.
    ///
    /// So this holds a weak reference to the first column of the batch the
    /// read produced, drops the read's own handle, and asks whether some other
    /// owner remains. An Arrow `ArrayRef` is an `Arc`, so the answer is exact
    /// rather than inferred: a live upgrade means a second owner exists,
    /// wherever it is.
    ///
    /// The SQL is the string `Session::nearest_row` itself builds —
    /// `Session::step_rows_sql` wrapped by `nearest::nearest_row_sql` —
    /// executed through `Session::execute_uncached`, which is where
    /// `nearest_row` obtains its batch. What it hands on from there is a
    /// `nearest::NearestRead`, whose width
    /// `the_reads_result_type_is_exactly_its_two_declared_fields_wide` pins, so
    /// between the two there is no route by which a batch reaches a caller.
    #[test]
    fn the_hover_query_keeps_no_batch_alive_once_it_has_been_read() {
        use std::sync::Arc;

        let yaml = r"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
";
        let (spec, analysis) = parse_and_analyse(yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("the fixture loads")
            .session;

        let probe = nearest::NearestProbe {
            x: nearest::NearestAxis {
                column: "x".to_string(),
                at: 1.0,
                per_pixel: 0.1,
            },
            y: nearest::NearestAxis {
                column: "y".to_string(),
                at: 10.0,
                per_pixel: 1.0,
            },
            read: vec!["x".to_string(), "y".to_string()],
            radius: 40.0,
        };

        // The read runs and finds something, so the batch below is a batch a
        // real hover produced rather than an empty result nothing could retain.
        let read = session.nearest_row(0, &probe).expect("the read runs");
        assert_eq!(read.rows, 1, "the read found {} rows", read.rows);

        // The same audience `nearest_row` reads at, so this is the string the
        // read runs rather than a neighbouring one.
        let rows_sql = session
            .step_rows_sql(0, RowsAudience::Plot)
            .expect("the step emits rows");
        let sql = nearest::nearest_row_sql(&rows_sql, &probe).expect("the probe is expressible");
        let witness = {
            let batches = session.execute_uncached(&sql).expect("the query runs");
            let batch = batches
                .iter()
                .find(|b| b.num_rows() > 0)
                .expect("the query returned a row");
            assert!(batch.num_columns() > 0, "the query projected no columns");
            Arc::downgrade(batch.column(0))
        };

        assert!(
            witness.upgrade().is_none(),
            "the batch the hover's query produced is still owned by something \
             after the read returned — a stream of pointer positions is \
             accumulating row data inside the session"
        );
    }

    // -----------------------------------------------------------------------
    // Session::distinct_values — the read-only options
    // seam for data-derived input widgets.
    // -----------------------------------------------------------------------

    /// A live session over a source with duplicated categories, a NULL row,
    /// and an integer column — the distinct_values fixture.
    fn distinct_fixture_session() -> Session {
        let yaml = r#"
data:
  t:
    - { region: west, n: 3 }
    - { region: east, n: 1 }
    - { region: west, n: 3 }
    - { region: ~, n: 2 }
    - { region: north, n: 1 }
plot:
  - mark: dot
    data: { from: t }
    x: n
    y: n
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session
    }

    /// values arrive ordered (ORDER BY value), de-duplicated, NULL
    /// rows excluded, in the column's native SpecValue variant.
    #[test]
    fn distinct_values_ordered_deduped_null_excluded() {
        let session = distinct_fixture_session();
        let dv = session
            .distinct_values("t", "region", 50)
            .expect("resolves");
        assert_eq!(
            dv.values,
            vec![
                SpecValue::String("east".to_string()),
                SpecValue::String("north".to_string()),
                SpecValue::String("west".to_string()),
            ],
            "ordered, de-duplicated, NULL excluded, native String variant"
        );
        assert!(!dv.truncated, "3 distinct values under a cap of 50");
    }

    /// an integer column surfaces native Integer variants — the
    /// variant identity is load-bearing for strict-variant default
    /// reconciliation and SQL emit downstream.
    #[test]
    fn distinct_values_native_integer_variant() {
        let session = distinct_fixture_session();
        let dv = session.distinct_values("t", "n", 50).expect("resolves");
        assert_eq!(
            dv.values,
            vec![
                SpecValue::Integer(1),
                SpecValue::Integer(2),
                SpecValue::Integer(3)
            ],
            "an integer column yields Integer, never a stringified value"
        );
    }

    /// a column exceeding the cap truncates to exactly `cap`
    /// values and sets the flag; a column at exactly the cap does not.
    #[test]
    fn distinct_values_cap_truncation_at_cap_plus_one() {
        let session = distinct_fixture_session();
        // 3 distinct regions, cap 2 → truncated to the first 2 in order.
        let dv = session.distinct_values("t", "region", 2).expect("resolves");
        assert!(dv.truncated, "cap+1 available → truncated flag set");
        assert_eq!(
            dv.values,
            vec![
                SpecValue::String("east".to_string()),
                SpecValue::String("north".to_string()),
            ],
            "exactly cap values, in order"
        );
        // Cap exactly equal to the distinct count → complete, not truncated.
        let dv = session.distinct_values("t", "region", 3).expect("resolves");
        assert!(!dv.truncated, "exactly-cap columns are complete");
        assert_eq!(dv.values.len(), 3);
    }

    /// a nonexistent column errors without poisoning the session —
    /// a subsequent query on the same session succeeds.
    #[test]
    fn distinct_values_bad_column_isolated() {
        let session = distinct_fixture_session();
        let err = session
            .distinct_values("t", "no_such_column", 50)
            .expect_err("a bad column errors");
        match err {
            EngineError::DistinctFailed {
                source_name,
                column,
                ..
            } => {
                assert_eq!(source_name, "t");
                assert_eq!(column, "no_such_column");
            }
            other => panic!("expected DistinctFailed, got {other:?}"),
        }
        // The session is not poisoned: the next call succeeds.
        let dv = session
            .distinct_values("t", "region", 50)
            .expect("session still usable");
        assert_eq!(dv.values.len(), 3);
    }

    #[test]
    fn nearest_row_skips_rows_excluded_by_mark_filter() {
        let yaml = "\
data:
  pts:
    - { x: 10.0, y: 10.0, keep: 0, name: Hidden }
    - { x: 12.0, y: 10.0, keep: 1, name: Shown }
plot:
  - mark: dot
    data: { from: pts }
    x: x
    y: y
    filter: keep
  - mark: dot
    data: { from: pts }
    x: x
    y: y
    filter: { sql: 'x > 11' }
  - mark: dot
    data: { from: pts }
    x: x
    y: y
    filter: nonexistent
";
        let (spec, analysis) = parse_and_analyse(yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("session")
            .session;
        let probe = nearest::NearestProbe {
            x: nearest::NearestAxis {
                column: "x".to_string(),
                at: 10.0,
                per_pixel: 1.0,
            },
            y: nearest::NearestAxis {
                column: "y".to_string(),
                at: 10.0,
                per_pixel: 1.0,
            },
            read: vec!["name".to_string()],
            radius: 5.0,
        };
        // Column filter (`keep = 0` hidden, `keep = 1` shown): probing at (10, 10)
        // must skip Hidden and return Shown.
        let col_read = session.nearest_row(0, &probe).expect("col nearest");
        assert_eq!(col_read.rows, 1);
        assert_eq!(col_read.cells[0].value, "Shown");

        // SQL expression filter (`x > 11`): probing at (10, 10) must return Shown.
        let sql_read = session.nearest_row(1, &probe).expect("sql nearest");
        assert_eq!(sql_read.rows, 1);
        assert_eq!(sql_read.cells[0].value, "Shown");

        // Missing filter column fails closed with zero rows.
        let missing_read = session.nearest_row(2, &probe).expect("missing nearest");
        assert_eq!(missing_read.rows, 0);
        assert!(missing_read.cells.is_empty());
    }

    #[test]
    fn geometry_column_reads_through_session_window_and_region_reader() {
        let dir = tempfile::tempdir().unwrap();
        let pq = dir.path().join("geo.parquet");
        {
            let conn = duckdb::Connection::open_in_memory().unwrap();
            conn.execute_batch("INSTALL spatial; LOAD spatial;")
                .unwrap();
            conn.execute_batch(&format!(
                "COPY (SELECT 'Harbour' AS name, ST_Point(151.2093, -33.8688) AS geom) \
                 TO '{}' (FORMAT parquet)",
                pq.display()
            ))
            .unwrap();
        }
        let yaml = format!(
            "data:\n  opened:\n    file: {}\nplot:\n  - mark: barX\n    data: {{ from: opened }}\n",
            pq.file_name().unwrap().to_string_lossy()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, Some(dir.path()))
            .expect("session loads GEOMETRY parquet")
            .session;

        let schema = session
            .mark_schema(0)
            .expect("mark_schema succeeds on GEOMETRY column");
        assert_eq!(schema.fields().len(), 2);

        let all_rows = session
            .execute_step_rows(0, RowsAudience::Reader)
            .expect("execute_step_rows succeeds on GEOMETRY column");
        assert_eq!(all_rows.len(), 1);
        assert_eq!(all_rows[0].num_columns(), 2);
        assert_eq!(all_rows[0].num_rows(), 1);

        let view = RowsView::default();
        let batches = session
            .execute_step_rows_window_view(0, 0, 10, RowsAudience::Reader, &view)
            .expect("session window read succeeds on GEOMETRY column");
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].num_columns(), 2);
        assert_eq!(batches[0].num_rows(), 1);

        let reader = session.region_reader().expect("region reader");
        let sql = session
            .step_rows_window_view_sql(0, 0, 10, RowsAudience::Reader, &view)
            .expect("window sql");
        let bg = reader
            .query(&sql)
            .expect("region reader succeeds on GEOMETRY column");
        assert_eq!(bg.len(), 1);
        assert_eq!(bg[0].num_columns(), 2);
        assert_eq!(bg[0].num_rows(), 1);

        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let bg_cancellable = reader
            .query_unless(&sql, &cancelled)
            .expect("cancellable region reader succeeds on GEOMETRY column")
            .expect("not cancelled");
        assert_eq!(bg_cancellable.len(), 1);
        assert_eq!(bg_cancellable[0].num_columns(), 2);
        assert_eq!(bg_cancellable[0].num_rows(), 1);

        let table_page = session
            .table_input_page(&TableInputQuery {
                source: &TableSource::plain("opened"),
                columns: None,
                filter_by: None,
                self_source: "root/input[table]",
                sort: Some(("name", false)),
                offset: 0,
                limit: 10,
            })
            .expect("table_input_page succeeds on GEOMETRY column");
        assert_eq!(table_page.total_rows, 1);
        assert_eq!(table_page.columns.len(), 2);
        assert_eq!(table_page.rows.len(), 1);
    }

    #[test]
    fn table_input_page_preserves_schema_when_filtered_empty() {
        let yaml = "\
params:
  pick: { select: intersect }
data:
  t:
    - { name: Alice, score: 10, ratio: 1.5 }
    - { name: Bob, score: 20, ratio: 2.5 }
vconcat:
  - input: table
    from: t
    filterBy: $pick
";
        let (spec, analysis) = parse_and_analyse(yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("session")
            .session;
        session.propagate_selection(
            "pick",
            brightfield_spec::analysis::ComponentPath("root/other".to_string()),
            Predicate::Point {
                column: "\"name\"".to_string(),
                values: vec![ScalarValue::Text("Nobody".to_string())],
                meta: None,
            },
        );
        let page = session
            .table_input_page(&TableInputQuery {
                source: &TableSource::plain("t"),
                columns: None,
                filter_by: Some("pick"),
                self_source: "root/vconcat[0]/input[table]",
                sort: None,
                offset: 0,
                limit: 50,
            })
            .expect("empty filtered page");
        assert_eq!(page.total_rows, 0);
        assert!(page.rows.is_empty());
        assert_eq!(
            page.columns,
            vec![
                TableInputColumn {
                    name: "name".to_string(),
                    is_numeric: false,
                },
                TableInputColumn {
                    name: "score".to_string(),
                    is_numeric: true,
                },
                TableInputColumn {
                    name: "ratio".to_string(),
                    is_numeric: true,
                },
            ]
        );
    }

    #[test]
    fn schema_qualified_and_dotted_table_sources_query_cleanly() {
        let session = distinct_fixture_session();
        session
            .conn
            .execute_batch(
                "CREATE SCHEMA sales; \
                 CREATE TABLE sales.orders (region VARCHAR, amount DOUBLE); \
                 INSERT INTO sales.orders VALUES ('east', 10.0), ('west', 40.0); \
                 CREATE TABLE \"my.dotted\" (label VARCHAR, score DOUBLE); \
                 INSERT INTO \"my.dotted\" VALUES ('alpha', 5.0), ('beta', 15.0);",
            )
            .expect("create schema-qualified and dotted tables");

        let qualified =
            TableSource::qualified(vec!["sales".to_string(), "orders".to_string()]).unwrap();
        let dv = session
            .distinct_values_filtered(&qualified, "region", None, "", 50, false)
            .expect("qualified distinct");
        assert_eq!(
            dv.values,
            vec![
                SpecValue::String("east".to_string()),
                SpecValue::String("west".to_string()),
            ]
        );
        assert_eq!(
            session
                .column_min_max(&qualified, "amount", None, "")
                .expect("qualified min/max"),
            Some((10.0, 40.0))
        );
        let q_page = session
            .table_input_page(&TableInputQuery {
                source: &qualified,
                columns: None,
                filter_by: None,
                self_source: "",
                sort: None,
                offset: 0,
                limit: 10,
            })
            .expect("qualified table page");
        assert_eq!(q_page.total_rows, 2);
        assert_eq!(q_page.columns.len(), 2);

        // Single-string table name with a literal dot stays quoted as one identifier.
        let dotted = TableSource::plain("my.dotted");
        let dv_dot = session
            .distinct_values_filtered(&dotted, "label", None, "", 50, false)
            .expect("dotted distinct");
        assert_eq!(
            dv_dot.values,
            vec![
                SpecValue::String("alpha".to_string()),
                SpecValue::String("beta".to_string()),
            ]
        );
        assert_eq!(
            session
                .column_min_max(&dotted, "score", None, "")
                .expect("dotted min/max"),
            Some((5.0, 15.0))
        );
    }

    #[test]
    fn table_input_page_encodes_non_finite_floats_as_text_literals() {
        let session = distinct_fixture_session();
        session
            .conn
            .execute_batch(
                "CREATE TABLE floats (v DOUBLE); \
                 INSERT INTO floats VALUES (1.5), ('nan'::DOUBLE), ('inf'::DOUBLE), ('-inf'::DOUBLE);",
            )
            .expect("create floats table");
        let page = session
            .table_input_page(&TableInputQuery {
                source: &TableSource::plain("floats"),
                columns: None,
                filter_by: None,
                self_source: "",
                sort: None,
                offset: 0,
                limit: 10,
            })
            .expect("floats page");
        assert_eq!(page.rows.len(), 4);
        assert_eq!(page.rows[0].values[0], Some(ScalarValue::Float(1.5)));
        assert_eq!(
            page.rows[1].values[0],
            Some(ScalarValue::Text("nan".to_string()))
        );
        assert_eq!(
            page.rows[2].values[0],
            Some(ScalarValue::Text("inf".to_string()))
        );
        assert_eq!(
            page.rows[3].values[0],
            Some(ScalarValue::Text("-inf".to_string()))
        );
    }

    #[test]
    fn table_input_page_preserves_exact_decimal128_and_uint64_values() {
        let session = distinct_fixture_session();
        session
            .conn
            .execute_batch(
                "CREATE TABLE big_nums (d DECIMAL(18, 0), u UBIGINT); \
                 INSERT INTO big_nums VALUES \
                   (9007199254740992, 18446744073709551614), \
                   (9007199254740993, 18446744073709551615);",
            )
            .expect("create big_nums table");
        let page = session
            .table_input_page(&TableInputQuery {
                source: &TableSource::plain("big_nums"),
                columns: None,
                filter_by: None,
                self_source: "",
                sort: None,
                offset: 0,
                limit: 10,
            })
            .expect("big_nums page");
        assert_eq!(page.rows.len(), 2);
        assert_eq!(page.rows[0].cells[0], "9007199254740992");
        assert_eq!(page.rows[1].cells[0], "9007199254740993");
        assert_eq!(page.rows[0].cells[1], "18446744073709551614");
        assert_eq!(page.rows[1].cells[1], "18446744073709551615");
        let pred = Predicate::PointSet {
            fields: vec!["\"d\"".to_string(), "\"u\"".to_string()],
            tuples: vec![page.rows[1].values.clone()],
        };
        let matched: i64 = session
            .conn
            .query_row(
                &format!("SELECT count(*) FROM big_nums WHERE {pred}"),
                [],
                |r| r.get(0),
            )
            .expect("count exact row");
        assert_eq!(matched, 1, "hovering row 1 selects only row 1: {pred}");
    }

    #[test]
    fn table_input_page_sorted_batches_break_ties_deterministically() {
        let session = distinct_fixture_session();
        session
            .conn
            .execute_batch(
                "CREATE TABLE ties (grp INTEGER, id INTEGER); \
                 INSERT INTO ties SELECT 1, i FROM range(12) t(i);",
            )
            .expect("create ties table");
        let mut seen = Vec::new();
        for offset in [0, 3, 6, 9] {
            let page = session
                .table_input_page(&TableInputQuery {
                    source: &TableSource::plain("ties"),
                    columns: None,
                    filter_by: None,
                    self_source: "",
                    sort: Some(("grp", false)),
                    offset,
                    limit: 3,
                })
                .expect("batch");
            assert_eq!(page.rows.len(), 3);
            for row in page.rows {
                seen.push(row.cells[1].clone());
            }
        }
        let expected: Vec<String> = (0..12).map(|i| i.to_string()).collect();
        assert_eq!(seen, expected, "no duplicates or omissions across batches");
    }

    #[test]
    fn column_min_max_cache_skips_repeat_scans_during_slider_drag() {
        let mut session = distinct_fixture_session();
        let src = TableSource::plain("t");
        let first = session
            .column_min_max(&src, "n", None, "root/slider")
            .expect("first query");
        assert_eq!(first, Some((1.0, 3.0)));

        session.begin_scan_tally();
        let second = session
            .column_min_max(&src, "n", None, "root/slider")
            .expect("cached query");
        let tally = session.take_scan_tally();
        assert_eq!(second, Some((1.0, 3.0)));
        assert_eq!(
            tally.scans(),
            Some(0),
            "unchanged source and filter must hit the bounds cache with zero scans"
        );
        assert!(tally.statements.is_empty());

        // Mutating the underlying table and calling `observe_data_fingerprint`
        // (which calls `invalidate_derived_state`) clears the bounds cache so
        // the next read observes the updated bounds.
        session
            .conn
            .execute_batch("CREATE OR REPLACE VIEW t AS SELECT 10 AS n UNION ALL SELECT 99 AS n;")
            .expect("replace view");
        session.observe_data_fingerprint("v2");
        let after = session
            .column_min_max(&src, "n", None, "root/slider")
            .expect("post-invalidation query");
        assert_eq!(after, Some((10.0, 99.0)));
    }

    #[test]
    fn has_stable_source_order_uses_duckdb_plan() {
        let session = distinct_fixture_session();
        let dir = tempfile::tempdir().expect("tempdir");
        let parquet_path = dir.path().join("rows.parquet");
        let parquet_sql = parquet_path.to_string_lossy().replace('\'', "''");
        session
            .conn
            .execute_batch(&format!(
                "CREATE TABLE base_rows (is_distinct INTEGER, grp VARCHAR); \
                 INSERT INTO base_rows VALUES (3, 'a'), (1, 'b'), (2, 'a'); \
                 COPY base_rows TO '{parquet_sql}' (FORMAT PARQUET); \
                 CREATE VIEW parquet_view AS SELECT * FROM read_parquet('{parquet_sql}'); \
                 CREATE VIEW plain_with_distinct_col AS SELECT is_distinct, grp FROM base_rows; \
                 CREATE VIEW grouped_multiline AS SELECT grp, count(*) AS c FROM base_rows GROUP\nBY grp; \
                 CREATE VIEW nested_grouped AS SELECT * FROM grouped_multiline;"
            ))
            .expect("create views");
        assert!(session.has_stable_source_order(&TableSource::plain("base_rows")));
        assert!(
            session.has_stable_source_order(&TableSource::plain("parquet_view")),
            "parquet-backed view must preserve natural file scan order"
        );
        assert!(
            session.has_stable_source_order(&TableSource::plain("plain_with_distinct_col")),
            "column name `is_distinct` must not falsely trigger ORDER BY ALL"
        );
        assert!(
            !session.has_stable_source_order(&TableSource::plain("grouped_multiline")),
            "multiline GROUP BY view must use ORDER BY ALL"
        );
        assert!(
            !session.has_stable_source_order(&TableSource::plain("nested_grouped")),
            "nested view over grouped view must use ORDER BY ALL"
        );
    }

    #[test]
    fn query_while_stops_between_prepare_and_execution() {
        let yaml = "data:\n  t:\n    - { x: 1, y: 1 }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n";
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("session")
            .session;
        let reader = session.region_reader().expect("reader opens");

        // Stop fires on the second check (after `prepare`, before `query_arrow`).
        // The cross-join would run for minutes if execution started, yet
        // `prepare` still runs first: verified by checking invalid SQL below.
        let mut checks = 0usize;
        let started = std::time::Instant::now();
        let outcome = reader
            .query_while(
                "SELECT count(*) FROM range(100000000000) a, range(1000) b",
                || {
                    checks += 1;
                    checks >= 2
                },
            )
            .expect("stopping after prepare returns Ok(None)");
        assert!(outcome.is_none(), "execution was skipped after prepare");
        assert_eq!(checks, 2, "checked once before prepare and once after");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "did not execute the cross-join"
        );

        // Control: when the first check is false, `prepare` really runs and
        // rejects invalid SQL before the second check.
        let mut invalid_checks = 0usize;
        let err = reader.query_while("SELECT * FROM no_such_table_xyz", || {
            invalid_checks += 1;
            invalid_checks >= 2
        });
        assert!(err.is_err(), "prepare ran and rejected the missing table");
        assert_eq!(invalid_checks, 1, "stopped at prepare error before check 2");
    }
}

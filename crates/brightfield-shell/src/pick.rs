//! What a click, a resting pointer or a swept region picks from the marks a plot
//! drew, and the clause that makes of it.
//!
//! A [`Pick`] holds the rows a mark was drawn from, and finds what is under the
//! pointer in them without a query: the elements are placed by the scales on screen
//! ([`brightfield_render::mark::elements`]) and the values are read off their rows.

use arrow::array::{
    Array, BooleanArray, Float64Array, Int64Array, StringArray, TimestampMicrosecondArray,
};
use arrow::datatypes::{DataType, TimeUnit};
use arrow::record_batch::RecordBatch;
use brightfield_engine::SqlPredicate;
use brightfield_render::channel::ChannelMap;
use brightfield_render::mark as drawn;
use brightfield_render::pick::{self, Along, Element};
use brightfield_render::scale::{Scale, ScaleSet};
use brightfield_spec::analysis::PickSource;
use brightfield_spec::ast::SpecValue;
use brightfield_spec::vocab::MarkKind;
use brightfield_sql::ir::ScalarValue;

/// The values one element stands for, one for each field, `None` for a null.
pub type Tuple = Vec<Option<ScalarValue>>;

/// A mark as it was drawn: its kind, its rows and what it draws them on.
#[derive(Clone, Debug)]
pub struct DrawnMark {
    pub kind: MarkKind,
    pub rows: RecordBatch,
    pub channels: ChannelMap,
}

impl DrawnMark {
    fn elements(&self, scales: &ScaleSet) -> Vec<Element> {
        drawn::elements(self.kind, &self.rows, &self.channels, scales)
    }
}

/// What one interaction picks from.
#[derive(Clone, Debug)]
pub struct Pick {
    /// What the file asks for.
    pub source: PickSource,
    /// The mark it acts on, or `None` when that mark drew no rows.
    pub mark: Option<DrawnMark>,
    /// The marks of [`PickSource::behind`] that drew rows, nearest first.
    pub behind: Vec<DrawnMark>,
}

impl Pick {
    /// The values of the element under `p`, a point in the plot's own pixels.
    /// The mark is tried first and then those drawn behind it.
    #[must_use]
    pub fn at(&self, scales: &ScaleSet, p: kurbo::Point) -> Option<Tuple> {
        self.mark.iter().chain(&self.behind).find_map(|mark| {
            let row = pick::at(&mark.elements(scales), p)?;
            self.tuple(mark, row)
        })
    }

    /// Whether the rows drawn hold every column the pick reads. A mark that drew
    /// none has nothing missing.
    #[must_use]
    pub fn is_readable(&self) -> bool {
        self.mark.as_ref().is_none_or(|mark| {
            self.source
                .fields
                .iter()
                .all(|field| mark.rows.column_by_name(&field.column).is_some())
        })
    }

    /// The values of each element `area` touches, each once, in drawing order.
    #[must_use]
    pub fn touching(&self, scales: &ScaleSet, area: kurbo::Rect) -> Vec<Tuple> {
        let Some(mark) = &self.mark else {
            return Vec::new();
        };
        let mut seen = std::collections::HashSet::new();
        pick::touching(&mark.elements(scales), area)
            .into_iter()
            .filter_map(|row| self.tuple(mark, row))
            .filter(|tuple| seen.insert(tuple.clone()))
            .collect()
    }

    /// The values of the row nearest `p` within the pick's reach.
    #[must_use]
    pub fn nearest(&self, scales: &ScaleSet, along: Along, p: kurbo::Point) -> Option<Tuple> {
        let mark = self.mark.as_ref()?;
        let points = drawn::row_points_for(mark.kind, &mark.rows, &mark.channels, scales);
        let row = pick::nearest(&points, p, along, self.source.max_radius)?;
        self.tuple(mark, row)
    }

    /// The values of row `row` of the mark's own rows, as picking it gives them.
    #[must_use]
    pub fn row(&self, row: usize) -> Option<Tuple> {
        self.tuple(self.mark.as_ref()?, row)
    }

    fn tuple(&self, mark: &DrawnMark, row: usize) -> Option<Tuple> {
        self.source
            .fields
            .iter()
            .map(|field| value_at(&mark.rows, &field.column, row))
            .collect()
    }

    fn fields(&self) -> Vec<String> {
        self.source
            .fields
            .iter()
            .map(|field| field.clause.clause(crate::sql_ident::quote))
            .collect()
    }

    /// The clause that keeps the rows matching any of `tuples`. No tuples keeps
    /// no row, as a region drawn over nothing does.
    ///
    /// Values of one field with no null among them make a
    /// [`SqlPredicate::Point`], the clause that can be served from a
    /// pre-aggregated table.
    #[must_use]
    pub fn clause(&self, tuples: Vec<Tuple>) -> SqlPredicate {
        let mut fields = self.fields();
        let one_each: Option<Vec<ScalarValue>> = (fields.len() == 1 && !tuples.is_empty())
            .then(|| tuples.iter().map(|tuple| tuple[0].clone()).collect())
            .flatten();
        match one_each {
            Some(values) => SqlPredicate::Point {
                column: fields.remove(0),
                values,
                meta: None,
            },
            None => SqlPredicate::PointSet { fields, tuples },
        }
    }

    /// The values `clause` holds, when it is one this pick could have made.
    /// Under a `single` selection it may be another interaction's.
    #[must_use]
    pub fn chosen(&self, clause: &SqlPredicate) -> Vec<Tuple> {
        let own = self.fields();
        match clause {
            SqlPredicate::Point { column, values, .. } if own == [column.clone()] => {
                values.iter().map(|v| vec![Some(v.clone())]).collect()
            }
            SqlPredicate::PointSet { fields, tuples } if own == *fields => tuples.clone(),
            _ => Vec::new(),
        }
    }

    /// The category a band axis draws `value` under, read off a row that holds
    /// it. `column` is the clause's own spelling of the field.
    #[must_use]
    pub fn band_of(&self, column: &str, value: &ScalarValue, scale: &Scale) -> Option<String> {
        if !matches!(scale, Scale::Band { .. }) {
            return None;
        }
        let at = self.fields().iter().position(|field| field == column)?;
        let drawn_as = &self.source.fields[at].column;
        self.mark.iter().chain(&self.behind).find_map(|mark| {
            let keys = drawn::band_keys(&mark.rows, drawn_as, scale)?;
            // One row is read for each category, since its rows hold one value.
            let mut seen = std::collections::HashSet::new();
            keys.iter()
                .enumerate()
                .filter_map(|(row, key)| Some((row, key.as_ref()?)))
                .filter(|(_, key)| seen.insert(*key))
                .find(|(row, _)| {
                    value_at(&mark.rows, drawn_as, *row).flatten().as_ref() == Some(value)
                })
                .map(|(_, key)| key.clone())
        })
    }
}

/// What a plain value is set to by picking `tuple`: the value itself, or a list
/// when there are several.
#[must_use]
pub fn as_value(tuple: &Tuple) -> SpecValue {
    let one = |value: &Option<ScalarValue>| match value {
        None => SpecValue::Null,
        Some(ScalarValue::Float(f)) => SpecValue::Float(*f),
        Some(ScalarValue::Int(i)) => SpecValue::Integer(*i),
        Some(ScalarValue::RawNumber(s)) => s
            .parse::<i64>()
            .map(SpecValue::Integer)
            .or_else(|_| s.parse::<f64>().map(SpecValue::Float))
            .unwrap_or_else(|_| SpecValue::String(s.clone())),
        Some(ScalarValue::Text(s)) => SpecValue::String(s.clone()),
        Some(ScalarValue::Bool(b)) => SpecValue::Bool(*b),
        Some(instant @ (ScalarValue::TimestampMicros(us) | ScalarValue::TimestampTzMicros(us))) => {
            let zone = if matches!(instant, ScalarValue::TimestampTzMicros(_)) {
                "+00"
            } else {
                ""
            };
            chrono::DateTime::from_timestamp_micros(*us).map_or(SpecValue::Null, |at| {
                SpecValue::String(format!("{}{zone}", at.format("%Y-%m-%d %H:%M:%S%.f")))
            })
        }
    };
    match tuple.as_slice() {
        [value] => one(value),
        several => SpecValue::Array(several.iter().map(one).collect()),
    }
}

/// The value in `column` at `row`: `Some(None)` for a null, and `None` when the
/// rows have no such column or hold a kind of value no clause can compare.
///
/// A date, a decimal and every other kind with no literal of its own here is
/// written as DuckDB writes it, which it matches with the column alone and in a
/// pair (`every_kind_of_value_matches_the_row_it_was_read_from`).
pub(crate) fn value_at(
    rows: &RecordBatch,
    column: &str,
    row: usize,
) -> Option<Option<ScalarValue>> {
    let cell = rows.column_by_name(column)?.slice(row, 1);
    if cell.is_null(0) || matches!(cell.data_type(), DataType::Null) {
        return Some(None);
    }
    let cast = |to: &DataType| arrow::compute::cast(&cell, to).ok();
    let value = match cell.data_type() {
        DataType::Boolean => {
            ScalarValue::Bool(cell.as_any().downcast_ref::<BooleanArray>()?.value(0))
        }
        kind if kind.is_integer() && !matches!(kind, DataType::UInt64) => ScalarValue::Int(
            cast(&DataType::Int64)?
                .as_any()
                .downcast_ref::<Int64Array>()?
                .value(0),
        ),
        DataType::Float16 | DataType::Float32 | DataType::Float64 => {
            let number = cast(&DataType::Float64)?
                .as_any()
                .downcast_ref::<Float64Array>()?
                .value(0);
            if number.is_finite() {
                ScalarValue::Float(number)
            } else {
                // Only a quoted name says these in SQL.
                ScalarValue::Text(number.to_string().to_lowercase())
            }
        }
        DataType::Timestamp(unit, zone) if *unit != TimeUnit::Nanosecond => {
            let micros = cast(&DataType::Timestamp(TimeUnit::Microsecond, zone.clone()))?
                .as_any()
                .downcast_ref::<TimestampMicrosecondArray>()?
                .value(0);
            if zone.is_some() {
                ScalarValue::TimestampTzMicros(micros)
            } else {
                ScalarValue::TimestampMicros(micros)
            }
        }
        DataType::List(_)
        | DataType::LargeList(_)
        | DataType::FixedSizeList(..)
        | DataType::Struct(_)
        | DataType::Map(..)
        | DataType::Union(..) => return None,
        kind => {
            let text = cast(&DataType::Utf8)?;
            let text = text.as_any().downcast_ref::<StringArray>()?.value(0);
            ScalarValue::Text(match kind {
                DataType::Time32(_) | DataType::Time64(_) | DataType::Timestamp(..) => {
                    time_as_duckdb_writes(text)
                }
                _ => text.to_string(),
            })
        }
    };
    Some(Some(value))
}

/// A time of day or an instant with no zone, in the text DuckDB writes for it.
/// DuckDB compares one value with quoted text by reading the text as the
/// column's type, but compares a pair of values as text.
fn time_as_duckdb_writes(text: &str) -> String {
    let text = text.replace('T', " ");
    match text.split_once('.') {
        Some((whole, fraction)) => match fraction.trim_end_matches('0') {
            "" => whole.to_string(),
            kept => format!("{whole}.{kept}"),
        },
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::analysis::{ChannelField, ComponentPath, PickField};

    fn over(columns: &[&str], rows: Option<RecordBatch>) -> Pick {
        Pick {
            source: PickSource {
                mark: ComponentPath("root/plot[0]/mark[dot]".to_string()),
                behind: Vec::new(),
                fields: columns
                    .iter()
                    .map(|name| PickField {
                        column: (*name).to_string(),
                        clause: ChannelField::Column((*name).to_string()),
                    })
                    .collect(),
                max_radius: 40.0,
                to_value: false,
                brush: None,
            },
            mark: rows.map(|rows| DrawnMark {
                kind: MarkKind::Dot,
                rows,
                channels: ChannelMap::new(),
            }),
            behind: Vec::new(),
        }
    }

    /// Rows without the column a pick reads give it nothing, which a region must
    /// not take for having touched nothing.
    #[test]
    fn a_pick_is_readable_where_the_rows_hold_its_columns() {
        let rows = RecordBatch::try_from_iter([(
            "kind",
            std::sync::Arc::new(StringArray::from(vec!["a"])) as arrow::array::ArrayRef,
        )])
        .expect("one row");
        assert!(over(&["kind"], Some(rows.clone())).is_readable());
        assert!(!over(&["kind", "shop"], Some(rows)).is_readable());
        assert!(over(&["shop"], None).is_readable());
    }

    /// Each value read off a drawn row makes a clause that DuckDB matches with
    /// that row and no other, whatever the column's type, a null included.
    #[test]
    fn every_kind_of_value_matches_the_row_it_was_read_from() {
        let db = duckdb::Connection::open_in_memory().expect("opens");
        for (kind, one, two) in [
            ("INTEGER", "1", "2"),
            ("UBIGINT", "18446744073709551615", "2"),
            ("HUGEINT", "170141183460469231731687303715884105727", "2"),
            ("DECIMAL(9, 2)", "1.50", "1.51"),
            ("FLOAT", "0.1", "0.2"),
            ("DOUBLE", "0.1", "1e300"),
            ("DOUBLE", "'nan'", "'inf'"),
            ("BOOLEAN", "true", "false"),
            ("VARCHAR", "'it''s'", "''"),
            ("DATE", "'2025-01-06'", "'2025-01-13'"),
            ("TIME", "'10:20:30.5'", "'10:20:31'"),
            ("TIMESTAMP", "'2025-01-06 10:20:30.123456'", "'2025-01-06'"),
            (
                "TIMESTAMP_NS",
                "'2025-01-06 10:20:30.123456789'",
                "'2025-01-06'",
            ),
            (
                "TIMESTAMPTZ",
                "'2025-01-06 10:20:30+02'",
                "'2025-01-06 00:00:00+00'",
            ),
            ("UUID", "'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'", "uuid()"),
            ("ENUM('x', 'y')", "'x'", "'y'"),
        ] {
            db.execute_batch(&format!(
                "CREATE OR REPLACE TABLE t AS SELECT * FROM (VALUES (1, {one}::{kind}), \
                 (2, {two}::{kind}), (3, NULL::{kind})) r(id, v) ORDER BY id"
            ))
            .unwrap_or_else(|e| panic!("{kind}: {e}"));
            let rows: Vec<RecordBatch> = db
                .prepare("SELECT * FROM t ORDER BY id")
                .expect("prepares")
                .query_arrow([])
                .expect("runs")
                .collect();
            for columns in [&["v"][..], &["id", "v"][..]] {
                let pick = over(columns, Some(rows[0].clone()));
                let mark = pick.mark.as_ref().expect("it has rows");
                for row in 0..3 {
                    let tuple = pick
                        .tuple(mark, row)
                        .unwrap_or_else(|| panic!("{kind}: row {row} has a value"));
                    let clause = pick.clause(vec![tuple.clone()]);
                    let matched: Vec<i32> = db
                        .prepare(&format!("SELECT id FROM t WHERE {clause}"))
                        .and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
                        .unwrap_or_else(|e| panic!("{kind}: {clause}: {e}"));
                    assert_eq!(matched, [row as i32 + 1], "{kind}: {clause}");
                    assert_eq!(pick.chosen(&clause), [tuple], "{kind}: {clause}");
                }
            }
        }
    }

    /// A column that a clause cannot compare, or that the rows do not have, picks
    /// nothing.
    #[test]
    fn a_value_no_clause_can_compare_is_not_picked() {
        let db = duckdb::Connection::open_in_memory().expect("opens");
        let rows: Vec<RecordBatch> = db
            .prepare("SELECT [1, 2] AS v")
            .expect("prepares")
            .query_arrow([])
            .expect("runs")
            .collect();
        for column in ["v", "gone"] {
            let pick = over(&[column], Some(rows[0].clone()));
            let mark = pick.mark.as_ref().expect("it has rows");
            assert_eq!(pick.tuple(mark, 0), None, "{column}");
        }
    }

    /// Another interaction's clause, over other fields, is not a choice of this
    /// one's.
    #[test]
    fn a_clause_over_other_fields_is_not_this_picks_choice() {
        let clause = over(&["a"], None).clause(vec![vec![Some(ScalarValue::Int(1))]]);
        assert!(over(&["b"], None).chosen(&clause).is_empty());
        assert!(over(&["a", "b"], None).chosen(&clause).is_empty());
    }

    #[test]
    fn a_plain_value_is_one_value_or_a_list() {
        assert_eq!(
            as_value(&vec![Some(ScalarValue::Int(3))]),
            SpecValue::Integer(3)
        );
        assert_eq!(
            as_value(&vec![Some(ScalarValue::Text("a".to_string())), None]),
            SpecValue::Array(vec![SpecValue::String("a".to_string()), SpecValue::Null])
        );
        assert_eq!(
            as_value(&vec![Some(ScalarValue::TimestampMicros(1_500_000))]),
            SpecValue::String("1970-01-01 00:00:01.500".to_string())
        );
    }
}

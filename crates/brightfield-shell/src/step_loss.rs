//! **What a step lost**: the rows a filter left out, or the values a step
//! could not convert, as one value the spine's row, the closed drawer's row
//! and the Inspector's Step section all read, so they say one count in the
//! same words.
//!
//! "Left out" is said of a step that filters and of no other: a join or a
//! summary has fewer rows for a reason of its own. What was not converted is
//! counted in values and never in rows, since the row stays, and one row can
//! fail in two columns.
//!
//! Nothing here reads a database. The counts come from the run's record, and,
//! for a step that fits columns to a layout or a filter whose table a later
//! step changes, from a query the window runs on a worker
//! (`window/step_loss.rs`).

use std::collections::{BTreeMap, BTreeSet};

use crate::column_header::thousands;
use crate::sql_ident::quote;

/// The words a step's row says while its values are still being counted.
pub const NOT_COUNTED_YET: &str = "not counted yet";

/// The words a step's row says when its values could not be counted. The Step
/// section says why.
pub const COULD_NOT_BE_COUNTED: &str = "could not be counted";

/// `1 value not converted`, `105 values not converted`: what the spine, the
/// grid's pill and the Step section call values a step could not convert.
#[must_use]
pub fn values_not_converted(n: u64) -> String {
    format!("{} not converted", values(n))
}

/// `1 value`, `105 values`.
#[must_use]
pub fn values(n: u64) -> String {
    let noun = if n == 1 { "value" } else { "values" };
    format!("{} {noun}", thousands(n))
}

/// `1 row left out`, `105 rows left out`.
#[must_use]
pub fn rows_left_out(n: u64) -> String {
    let noun = if n == 1 { "row" } else { "rows" };
    format!("{} {noun} left out", thousands(n))
}

/// What a step does to the rows it reads, as far as saying what it lost goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// Keeps the rows of `table` a condition is true for. `left_out` is the
    /// query of the others, where the condition would say the same again.
    Filter {
        /// The table it reads.
        table: String,
        /// The query of the rows it left out.
        left_out: Option<String>,
    },
    /// Fits columns to a layout, clearing a value that will not convert or
    /// putting a default in its place.
    Layout(LayoutCasts),
    /// Changes one column's type, and fails when a value does not convert.
    TypeChange,
    /// Gives different rows from those it reads: a summary, a join, an unpivot
    /// or the removal of duplicates.
    Reshape,
    /// Anything else, of which only the rows it made are said.
    Other,
}

/// arc's operations whose rows are not those they read, by long name.
const RESHAPING: &[&str] = &[
    "summarise-rows",
    "rollup-rows",
    "pivot-table",
    "unpivot-table",
    "resample-series",
    "join-tables",
    "join-fuzzy",
    "join-positional",
    "join-range",
    "join-spatial",
    "merge-tables",
    "dedupe-rows",
    "pick-survivor",
];

/// Read the step whose whole text is `sql`. Parsing the text takes DuckDB some
/// milliseconds, so ask from a worker.
#[must_use]
pub fn kind_of(sql: &str) -> StepKind {
    if let Some(request) = crate::generated::recorded_request(sql) {
        match request.long_name.as_str() {
            "map-schema" => {
                return LayoutCasts::of(&request).map_or(StepKind::Other, StepKind::Layout);
            }
            "cast-column" => return StepKind::TypeChange,
            name if RESHAPING.contains(&name) => return StepKind::Reshape,
            _ => {}
        }
    }
    match brightfield_engine::filter_step::filter_step(sql) {
        Some(read) => StepKind::Filter {
            table: read.table,
            left_out: read.left_out,
        },
        None => StepKind::Other,
    }
}

/// One column a layout step converts.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LayoutCast {
    from: String,
    to: String,
    /// The type, as SQL.
    ty: String,
}

/// The columns a step that fits a table to a layout converts, when it is set
/// to clear a value that will not convert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutCasts {
    /// The table it reads.
    pub table: String,
    casts: Vec<LayoutCast>,
}

impl LayoutCasts {
    /// The casts of a recorded `map-schema` step, or `None` where it converts
    /// no column or a value that will not convert fails it.
    fn of(request: &crate::operation::StepRequest) -> Option<Self> {
        let arg = |key: &str| {
            request
                .args
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        if arg("try_cast") != Some("true") {
            return None;
        }
        let mapping: Vec<serde_json::Value> = serde_json::from_str(arg("mapping")?).ok()?;
        let casts: Vec<LayoutCast> = mapping
            .iter()
            .filter_map(|entry| {
                let text = |key: &str| Some(entry.get(key)?.as_str()?.to_string());
                Some(LayoutCast {
                    from: text("from")?,
                    to: text("to")?,
                    ty: text("type")?,
                })
            })
            .collect();
        (!casts.is_empty()).then(|| Self {
            table: request.on.clone().unwrap_or_default(),
            casts,
        })
    }

    /// The query that counts the values that did not convert: those present in
    /// the table the step reads that the type asked for does not take, whatever
    /// the step put in their place. A default hides nothing from it.
    #[must_use]
    pub fn count_sql(&self) -> String {
        let counts: Vec<String> = self
            .casts
            .iter()
            .map(|cast| format!("count(*) FILTER (WHERE {})", cast.fails()))
            .collect();
        format!(
            "SELECT ({})::UBIGINT FROM {}",
            counts.join(" + "),
            quote(&self.table)
        )
    }

    /// The query of those values, one row for each: the layout's column, the
    /// value as it was, and the row it came from.
    #[must_use]
    pub fn values_sql(&self) -> String {
        let table = quote(&self.table);
        let each: Vec<String> = self
            .casts
            .iter()
            .map(|cast| {
                format!(
                    "SELECT '{}' AS \"column\", CAST({} AS VARCHAR) AS \"value\", * FROM {table} \
                     WHERE {}",
                    cast.to.replace('\'', "''"),
                    quote(&cast.from),
                    cast.fails()
                )
            })
            .collect();
        each.join(" UNION ALL ")
    }
}

impl LayoutCast {
    /// The condition a value of this column fails to convert under.
    fn fails(&self) -> String {
        let from = quote(&self.from);
        format!(
            "{from} IS NOT NULL AND TRY_CAST({from} AS {}) IS NULL",
            self.ty
        )
    }
}

/// How a count made by a query stands: a layout step's values, or the rows a
/// filter left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueCount {
    /// Counted.
    Counted(u64),
    /// The count failed, for this reason.
    Failed(String),
}

/// Why the window starts no query over a Protocol's tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    /// The words on the step's row.
    pub row: &'static str,
    /// The sentence in the Step section.
    pub said: String,
}

/// What the window knows of a Protocol's steps that its graph and its run
/// record do not say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StepReadings {
    /// What each SQL step does. A step not read yet is absent.
    pub kinds: BTreeMap<String, StepKind>,
    /// The views the steps make, in small letters. A view's rows change with
    /// the tables it reads.
    pub views: BTreeSet<String>,
    /// Each count a query made for the run on screen: a layout step's, and a
    /// filter's where a later step changes its table. One being counted is
    /// absent.
    pub counts: BTreeMap<String, ValueCount>,
    /// Why no query is started, while none is.
    pub held: Option<Held>,
}

/// What a step lost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loss {
    /// Nothing is said: the step is not one that loses anything, or it is not
    /// known what kind it is.
    None,
    /// Rows a filter left out.
    RowsLeftOut(u64),
    /// Values that did not convert.
    ValuesNotConverted(u64),
    /// Still being counted.
    NotCounted,
    /// Could not be counted, for this reason.
    Uncounted(String),
    /// Not counted because no query is started.
    Held(Held),
}

/// A step's rows and what it lost, for the last run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepLoss {
    /// Each table it reads with its rows, where they are part of the answer.
    pub rows_in: Vec<(String, u64)>,
    /// The rows it made.
    pub rows_out: Option<u64>,
    /// What it lost.
    pub loss: Loss,
    /// Whether it is a filter, so what it lost is rows and not values.
    pub filters: bool,
    /// Whether what it lost can be shown: a filter on the time or chance may
    /// leave out other rows when it is asked again.
    pub can_show: bool,
    /// Whether the counts are of a run the step, or something above it, has
    /// changed since, or of no run. None of them are then said.
    pub needs_run: bool,
}

impl Loss {
    /// The words after the row count on the step's row: `105 left out`,
    /// `105 values not converted`. `None` where there is no loss to say, so
    /// the row reads as another step's does.
    #[must_use]
    pub fn row_words(&self) -> Option<String> {
        match self {
            Self::None | Self::RowsLeftOut(0) | Self::ValuesNotConverted(0) => None,
            Self::RowsLeftOut(n) => Some(format!("{} left out", thousands(*n))),
            Self::ValuesNotConverted(n) => Some(values_not_converted(*n)),
            Self::NotCounted => Some(NOT_COUNTED_YET.to_string()),
            Self::Uncounted(_) => Some(COULD_NOT_BE_COUNTED.to_string()),
            Self::Held(held) => Some(held.row.to_string()),
        }
    }
}

/// The words of several steps' losses on one row, as a closed drawer says
/// those of the steps it holds: the rows left out, the values not converted,
/// and then whether some are still to count or could not be.
#[must_use]
pub fn together<'a>(losses: impl IntoIterator<Item = &'a Loss>) -> Option<String> {
    let (mut rows, mut values) = (0u64, 0u64);
    let mut open: Vec<String> = Vec::new();
    for loss in losses {
        match loss {
            Loss::RowsLeftOut(n) => rows = rows.saturating_add(*n),
            Loss::ValuesNotConverted(n) => values = values.saturating_add(*n),
            other => {
                if let Some(words) = other.row_words().filter(|w| !open.contains(w)) {
                    open.push(words);
                }
            }
        }
    }
    let mut said: Vec<String> = Vec::new();
    if rows > 0 {
        said.push(rows_left_out(rows));
    }
    if values > 0 {
        said.push(values_not_converted(values));
    }
    said.extend(open);
    (!said.is_empty()).then(|| said.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: &str = "-- generated: map-schema on orders\n\
        -- operation: {\"arguments\":{\"mapping\":[{\"from\":\"amount\",\"to\":\"total\",\"type\":\"DOUBLE\"},\
        {\"from\":\"day\",\"to\":\"day\",\"type\":\"DATE\",\"default\":\"'2026-01-01'\"},\
        {\"from\":\"id\",\"to\":\"id\"}],\"try_cast\":true},\"on\":\"orders\",\"operation\":\"map-schema\"}\n\
        CREATE OR REPLACE TABLE \"fitted\" AS\nSELECT 1;\n";

    fn orders() -> duckdb::Connection {
        let conn = duckdb::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE orders AS SELECT * FROM (VALUES ('1', '12.5', '2026-02-01'), \
             ('2', '£3', 'soon'), ('3', NULL, NULL), ('4', 'n/a', '2026-02-04')) t(id, amount, day)",
        )
        .unwrap();
        conn
    }

    #[test]
    fn a_layout_steps_values_are_counted_whatever_took_their_place() {
        let StepKind::Layout(casts) = kind_of(LAYOUT) else {
            panic!("a layout step");
        };
        let conn = orders();
        let n: u64 = conn
            .query_row(&casts.count_sql(), [], |r| r.get(0))
            .unwrap();
        // Order 2 fails in both columns, and its day has a default.
        assert_eq!(n, 3);
        let mut rows = conn
            .prepare(&format!(
                "SELECT \"column\", \"value\", id FROM ({}) ORDER BY 1, 2",
                casts.values_sql()
            ))
            .unwrap();
        let rows: Vec<(String, String, String)> = rows
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let of = |c: &str, v: &str, id: &str| (c.to_string(), v.to_string(), id.to_string());
        assert_eq!(
            rows,
            [
                of("day", "soon", "2"),
                of("total", "n/a", "4"),
                of("total", "£3", "2")
            ]
        );
    }

    #[test]
    fn a_layout_that_fails_on_a_bad_value_has_none_to_count() {
        let strict = LAYOUT.replace("\"try_cast\":true", "\"try_cast\":false");
        assert_eq!(kind_of(&strict), StepKind::Other);
    }

    #[test]
    fn each_kind_of_step_is_told_apart() {
        let recorded = |name: &str| {
            format!(
                "-- generated: {name} on orders\n-- operation: \
                 {{\"arguments\":{{}},\"on\":\"orders\",\"operation\":\"{name}\"}}\n\
                 CREATE OR REPLACE TABLE a AS SELECT * FROM orders WHERE 1 = 1;\n"
            )
        };
        assert!(matches!(
            kind_of("CREATE TABLE a AS SELECT id FROM orders WHERE amount > 1"),
            StepKind::Filter { table, .. } if table == "orders"
        ));
        assert_eq!(kind_of(&recorded("cast-column")), StepKind::TypeChange);
        for name in [
            "join-tables",
            "dedupe-rows",
            "unpivot-table",
            "summarise-rows",
        ] {
            assert_eq!(kind_of(&recorded(name)), StepKind::Reshape, "{name}");
        }
        assert_eq!(
            kind_of("CREATE TABLE a AS SELECT count(*) FROM orders WHERE amount > 1"),
            StepKind::Other
        );
    }

    #[test]
    fn one_count_is_said_in_one_set_of_words() {
        assert_eq!(
            Loss::RowsLeftOut(1105).row_words().as_deref(),
            Some("1,105 left out")
        );
        assert_eq!(
            Loss::ValuesNotConverted(1).row_words().as_deref(),
            Some("1 value not converted")
        );
        assert_eq!(Loss::RowsLeftOut(0).row_words(), None);
        assert_eq!(Loss::ValuesNotConverted(0).row_words(), None);
        assert_eq!(
            Loss::Uncounted("why".to_string()).row_words().as_deref(),
            Some(COULD_NOT_BE_COUNTED)
        );
    }

    #[test]
    fn a_drawer_adds_up_what_its_steps_lost() {
        let losses = [
            Loss::RowsLeftOut(2),
            Loss::None,
            Loss::ValuesNotConverted(3),
            Loss::NotCounted,
            Loss::RowsLeftOut(1),
            Loss::NotCounted,
        ];
        assert_eq!(
            together(&losses).as_deref(),
            Some("3 rows left out, 3 values not converted, not counted yet")
        );
        assert_eq!(together(&[Loss::RowsLeftOut(0), Loss::None]), None);
    }
}

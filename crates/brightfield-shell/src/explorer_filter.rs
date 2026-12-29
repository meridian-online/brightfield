//! **The column explorer's filter**: the values a reader clicked in a
//! categorical card and the ranges they brushed on a histogram, and the SQL
//! each becomes.
//!
//! The rules are three. Within a column, clicked values accumulate: a row is
//! kept when it holds any of them (`IN (...)`). Across columns, and with the
//! grid's `where` and a brush on a chart, conditions combine with `AND`. And a
//! column that holds a filter is itself drawn over the rows the *other*
//! conditions keep ([`ExplorerFilterState::sql_excluding_column`]), so the
//! values beside the chosen one stay on screen to compare or to click.
//!
//! This module is text only: it reads no database and draws nothing. The
//! document publishes [`ExplorerFilterState::combined_sql`] to its charts and
//! grid (`app/explorer_filter.rs`), and the window profiles the rows it keeps
//! on a worker (`filter_profiles.rs`).

use std::collections::{BTreeMap, BTreeSet};

/// The component path the column explorer contributes its condition under.
///
/// Like the grid's, it names no plot, so no chart takes the clause for its
/// own brush: it narrows every chart, and only the explorer retracts it.
pub const EXPLORER_CONTRIBUTOR: &str = "column-explorer";

/// What a card says over rows that cannot be filtered because their step has
/// not run: its figures are a preview's, and a preview keeps no rows to narrow.
pub const RUN_TO_BRUSH: &str = "Run the step to brush its columns";

/// Why a card's values and histogram take no click over a statement's rows.
pub const STATEMENT_NOT_FILTERED: &str = "Close the statement to filter by a column's values";

/// Why a card's values and histogram take no click over rows no chart or grid
/// selection can narrow.
pub const ROWS_NOT_FILTERED: &str = "These rows cannot be filtered from here";

/// What a card of words says under them while its column still holds a
/// filter: a click on it lets the column's filter go.
pub const CLEAR_COLUMN_FILTER: &str = "Clear this column's filter";

/// What `Keep as filter` says on hover while the grid's `where` is a recorded
/// step and so takes no more.
pub const WHERE_ALREADY_RECORDED: &str = "This filter is already saved as a step";

/// What `Keep as filter` says on hover over a selection it cannot keep.
pub const SELECTION_NOT_KEPT: &str = "This selection cannot be kept as a filter";

/// A range brushed on a numeric or temporal histogram.
#[derive(Clone, Debug, PartialEq)]
pub struct RangeFilter {
    /// The low bound, in the column's units (microseconds for a date, time or
    /// timestamp), for drawing the brush over a histogram.
    pub lo: f64,
    /// The high bound, as [`Self::lo`].
    pub hi: f64,
    /// The condition DuckDB runs.
    pub sql: String,
}

/// A column name as a DuckDB identifier.
#[must_use]
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A column name or struct leaf field path as a DuckDB SQL expression:
/// `"col"` when `struct_path` is empty, `"category"."name"` when `struct_path`
/// is `["category", "name"]`.
#[must_use]
pub fn quote_column_path(name: &str, struct_path: &[String]) -> String {
    brightfield_engine::quote_column_path(name, struct_path)
}

/// A string as a DuckDB string literal. DuckDB's plain quoted string has no
/// backslash escapes, so `\N` is the two characters it reads as, and the only
/// character to double is the quote itself.
#[must_use]
pub fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// **A numeric range as a filter**: `lo <= column < hi`, or `<= hi` where the
/// range ends on the column's largest value, so the last bin keeps it.
#[must_use]
pub fn numeric_range(column: &str, lo: f64, hi: f64, closed: bool) -> RangeFilter {
    numeric_range_path(column, &[], lo, hi, closed)
}

/// [`numeric_range`] for a top-level column or struct leaf field path.
#[must_use]
pub fn numeric_range_path(
    column: &str,
    struct_path: &[String],
    lo: f64,
    hi: f64,
    closed: bool,
) -> RangeFilter {
    let q = quote_column_path(column, struct_path);
    let upper = if closed { "<=" } else { "<" };
    RangeFilter {
        lo,
        hi,
        sql: format!("{q} >= {lo} AND {q} {upper} {hi}"),
    }
}

/// Whether a DuckDB type is a time of day rather than a date or a timestamp.
fn is_time_of_day(storage: &str) -> bool {
    let upper = storage.trim().to_ascii_uppercase();
    upper.starts_with("TIME") && !upper.starts_with("TIMESTAMP")
}

/// A count of microseconds as the literal a column of `storage` compares
/// with: a time of day for a `TIME` column, and a timestamp otherwise (which
/// a `DATE` column is compared with as midnight). `None` for a value no
/// calendar date holds.
fn temporal_literal(storage: &str, micros: i64) -> Option<String> {
    if is_time_of_day(storage) {
        let micros = micros.clamp(0, 86_400_000_000 - 1);
        let (secs, sub) = (micros / 1_000_000, micros % 1_000_000);
        return Some(format!(
            "TIME '{:02}:{:02}:{:02}.{sub:06}'",
            secs / 3600,
            (secs / 60) % 60,
            secs % 60
        ));
    }
    let at = chrono::DateTime::from_timestamp_micros(micros)?;
    let year = chrono::Datelike::year(&at);
    if !(1..=9999).contains(&year) {
        return None;
    }
    let text = at.format("%Y-%m-%d %H:%M:%S%.6f");
    let zoned = storage.to_ascii_uppercase().contains("TIME ZONE")
        || storage.trim().eq_ignore_ascii_case("TIMESTAMPTZ");
    Some(if zoned {
        format!("TIMESTAMPTZ '{text}+00'")
    } else {
        format!("TIMESTAMP '{text}'")
    })
}

/// **A range of a date, time or timestamp column as a filter**, its bounds in
/// microseconds as the profile counts them (since the epoch, or since
/// midnight for a time of day): `lo <= column < hi`, or `<= hi` where the
/// range ends on the column's latest value.
#[must_use]
pub fn temporal_range(
    column: &str,
    storage: &str,
    lo_us: i64,
    hi_us: i64,
    closed: bool,
) -> RangeFilter {
    temporal_range_path(column, &[], storage, lo_us, hi_us, closed)
}

/// [`temporal_range`] for a top-level column or struct leaf field path.
#[must_use]
pub fn temporal_range_path(
    column: &str,
    struct_path: &[String],
    storage: &str,
    lo_us: i64,
    hi_us: i64,
    closed: bool,
) -> RangeFilter {
    let q = quote_column_path(column, struct_path);
    let upper = if closed { "<=" } else { "<" };
    let sql = match (
        temporal_literal(storage, lo_us),
        temporal_literal(storage, hi_us),
    ) {
        (Some(lo), Some(hi)) => format!("{q} >= {lo} AND {q} {upper} {hi}"),
        // A bound no literal spells is compared as the profile measured it.
        _ => format!("epoch_us({q}) >= {lo_us} AND epoch_us({q}) {upper} {hi_us}"),
    };
    RangeFilter {
        lo: lo_us as f64,
        hi: hi_us as f64,
        sql,
    }
}

/// A condition as one operand of an `AND`: as it is when it is already inside
/// parentheses, and inside a pair otherwise.
fn operand(sql: &str) -> String {
    let sql = sql.trim();
    if enclosed(sql) {
        sql.to_owned()
    } else if sql.contains("--") {
        // A comment at its end would take the closing parenthesis.
        format!("({sql}\n)")
    } else {
        format!("({sql})")
    }
}

/// Whether `sql` opens with a parenthesis that its last character closes,
/// reading quoted strings and identifiers as text.
fn enclosed(sql: &str) -> bool {
    if !sql.starts_with('(') || !sql.ends_with(')') {
        return false;
    }
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let last = sql.len() - 1;
    for (at, ch) in sql.char_indices() {
        match quote {
            // A doubled quote closes and opens again, which reads the same.
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                '(' => depth += 1,
                ')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 && at != last {
                        return false;
                    }
                }
                _ => {}
            },
        }
    }
    depth == 0 && quote.is_none()
}

/// What the reader has filtered by in the column explorer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExplorerFilterState {
    /// The values clicked in each categorical column; `None` is SQL NULL.
    values: BTreeMap<String, BTreeSet<Option<String>>>,
    /// The range brushed on each numeric or temporal column.
    ranges: BTreeMap<String, RangeFilter>,
    /// Optional struct leaf field path for filtered struct fields, keyed by
    /// display name (e.g. `"category.name"` -> `["category", "name"]`).
    sql_paths: BTreeMap<String, Vec<String>>,
}

impl ExplorerFilterState {
    /// Whether no column holds a filter.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.ranges.is_empty()
    }

    /// The columns that hold a filter, in name order.
    #[must_use]
    pub fn columns(&self) -> Vec<&str> {
        let mut out: BTreeSet<&str> = self.values.keys().map(String::as_str).collect();
        out.extend(self.ranges.keys().map(String::as_str));
        out.into_iter().collect()
    }

    /// Struct field identifier path recorded for `column`, or an empty slice
    /// for a top-level column.
    #[must_use]
    pub fn sql_path_of(&self, column: &str) -> &[String] {
        self.sql_paths.get(column).map_or(&[], Vec::as_slice)
    }

    /// Whether `column` holds a filter.
    #[must_use]
    pub fn filters(&self, column: &str) -> bool {
        self.values.contains_key(column) || self.ranges.contains_key(column)
    }

    /// The values chosen in `column`.
    #[must_use]
    pub fn values_of(&self, column: &str) -> Option<&BTreeSet<Option<String>>> {
        self.values.get(column)
    }

    /// Whether `value` (`None` for SQL NULL) is chosen in `column`.
    #[must_use]
    pub fn holds(&self, column: &str, value: Option<&str>) -> bool {
        self.values
            .get(column)
            .is_some_and(|set| set.iter().any(|held| held.as_deref() == value))
    }

    /// The range brushed on `column`.
    #[must_use]
    pub fn range_of(&self, column: &str) -> Option<&RangeFilter> {
        self.ranges.get(column)
    }

    /// Choose `value` in `column`, or let it go when it is already chosen. A
    /// column whose last value is let go holds no filter.
    pub fn toggle_value(&mut self, column: &str, value: Option<String>) {
        self.toggle_value_with_path(column, &[], value);
    }

    /// [`Self::toggle_value`], recording `struct_path` when `column` is a
    /// struct leaf field so generated SQL reads `"struct"."field"`.
    pub fn toggle_value_with_path(
        &mut self,
        column: &str,
        struct_path: &[String],
        value: Option<String>,
    ) {
        let set = self.values.entry(column.to_owned()).or_default();
        if !set.remove(&value) {
            set.insert(value);
        }
        if set.is_empty() {
            self.values.remove(column);
            if !self.ranges.contains_key(column) {
                self.sql_paths.remove(column);
            }
        } else if !struct_path.is_empty() {
            self.sql_paths
                .insert(column.to_owned(), struct_path.to_vec());
        }
    }

    /// Keep `range` as `column`'s brush, in place of any it held.
    pub fn set_range(&mut self, column: &str, range: RangeFilter) {
        self.set_range_with_path(column, &[], range);
    }

    /// [`Self::set_range`], recording `struct_path` when `column` is a struct
    /// leaf field.
    pub fn set_range_with_path(
        &mut self,
        column: &str,
        struct_path: &[String],
        range: RangeFilter,
    ) {
        self.ranges.insert(column.to_owned(), range);
        if !struct_path.is_empty() {
            self.sql_paths
                .insert(column.to_owned(), struct_path.to_vec());
        }
    }

    /// Let go of `column`'s filter. Returns whether it held one.
    pub fn clear_column(&mut self, column: &str) -> bool {
        let values = self.values.remove(column).is_some();
        let range = self.ranges.remove(column).is_some();
        self.sql_paths.remove(column);
        values || range
    }

    /// Let go of every filter.
    pub fn clear(&mut self) {
        self.values.clear();
        self.ranges.clear();
        self.sql_paths.clear();
    }

    /// **The rows `values` of `column` keep, as DuckDB SQL**: `=` for one
    /// value, `IN (...)` for several, `IS NULL` for SQL NULL, and the two
    /// joined by `OR` inside parentheses where both were chosen. A string that
    /// spells `NULL` is a string, quoted like any other, and the empty string
    /// is `''`.
    #[must_use]
    pub fn format_equality_clause(column: &str, values: &BTreeSet<Option<String>>) -> String {
        Self::format_equality_clause_path(column, &[], values)
    }

    /// [`Self::format_equality_clause`] for a top-level column or struct leaf
    /// field path.
    #[must_use]
    pub fn format_equality_clause_path(
        column: &str,
        struct_path: &[String],
        values: &BTreeSet<Option<String>>,
    ) -> String {
        let q = quote_column_path(column, struct_path);
        let texts: Vec<String> = values
            .iter()
            .flatten()
            .map(|value| quote_literal(value))
            .collect();
        let null = values.contains(&None);
        let held = match texts.as_slice() {
            [] => None,
            [one] => Some(format!("{q} = {one}")),
            many => Some(format!("{q} IN ({})", many.join(", "))),
        };
        match (held, null) {
            (Some(held), true) => format!("({held} OR {q} IS NULL)"),
            (Some(held), false) => held,
            (None, true) => format!("{q} IS NULL"),
            // No value keeps no row; a column is never held with none.
            (None, false) => "FALSE".to_owned(),
        }
    }

    /// The condition `column`'s own filter is, when it holds one.
    #[must_use]
    pub fn column_sql(&self, column: &str) -> Option<String> {
        let path = self.sql_path_of(column);
        let values = self
            .values
            .get(column)
            .map(|set| Self::format_equality_clause_path(column, path, set));
        let range = self.ranges.get(column).map(|range| range.sql.clone());
        match (values, range) {
            (Some(values), Some(range)) => Some(format!("{values} AND {range}")),
            (one, other) => one.or(other),
        }
    }

    /// The explorer's own condition: the filtered columns' conditions joined
    /// by `AND`, apart from `skip`'s.
    fn own_sql(&self, skip: Option<&str>) -> Option<String> {
        let parts: Vec<String> = self
            .columns()
            .into_iter()
            .filter(|column| skip != Some(*column))
            .filter_map(|column| self.column_sql(column))
            .collect();
        (!parts.is_empty()).then(|| parts.join(" AND "))
    }

    /// The explorer's condition joined to the grid's `where` and a chart's
    /// brush, each of those inside parentheses of its own.
    fn joined(
        own: Option<String>,
        grid_where: Option<&str>,
        chart_brush: Option<&str>,
    ) -> Option<String> {
        let outer: Vec<&str> = [grid_where, chart_brush]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|sql| !sql.is_empty())
            .collect();
        match (outer.as_slice(), own) {
            ([], own) => own,
            ([one], None) => Some((*one).to_owned()),
            (outer, own) => {
                let mut parts: Vec<String> = outer.iter().map(|sql| operand(sql)).collect();
                parts.extend(own);
                Some(parts.join(" AND "))
            }
        }
    }

    /// **The rows the conditions keep together**: the grid's `where`, a
    /// chart's brush and each filtered column's condition, joined by `AND`.
    /// `None` when there is no condition to join.
    #[must_use]
    pub fn combined_sql(
        &self,
        grid_where: Option<&str>,
        chart_brush: Option<&str>,
    ) -> Option<String> {
        Self::joined(self.own_sql(None), grid_where, chart_brush)
    }

    /// **The rows the conditions keep apart from `column`'s own**: what
    /// `column`'s row and card are drawn over while it holds a filter, so its
    /// other values stay to compare. `None` when no other condition holds.
    #[must_use]
    pub fn sql_excluding_column(
        &self,
        column: &str,
        grid_where: Option<&str>,
        chart_brush: Option<&str>,
    ) -> Option<String> {
        Self::joined(self.own_sql(Some(column)), grid_where, chart_brush)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(values: &[Option<&str>]) -> BTreeSet<Option<String>> {
        values.iter().map(|v| v.map(str::to_owned)).collect()
    }

    #[test]
    fn a_where_that_ends_in_a_comment_keeps_the_condition_after_it() {
        let joined = ExplorerFilterState::default().combined_sql(Some("a > 1 -- note"), Some("b"));
        assert_eq!(joined.unwrap(), "(a > 1 -- note\n) AND (b)");
    }

    #[test]
    fn one_value_is_an_equality_and_several_an_in_list() {
        assert_eq!(
            ExplorerFilterState::format_equality_clause("iata", &set(&[Some("\\N")])),
            "\"iata\" = '\\N'"
        );
        assert_eq!(
            ExplorerFilterState::format_equality_clause("iata", &set(&[Some("b"), Some("a")])),
            "\"iata\" IN ('a', 'b')"
        );
    }

    #[test]
    fn null_is_is_null_and_a_string_spelling_null_is_a_string() {
        assert_eq!(
            ExplorerFilterState::format_equality_clause("c", &set(&[None])),
            "\"c\" IS NULL"
        );
        assert_eq!(
            ExplorerFilterState::format_equality_clause("c", &set(&[Some("NULL")])),
            "\"c\" = 'NULL'"
        );
        assert_eq!(
            ExplorerFilterState::format_equality_clause("c", &set(&[None, Some("NULL")])),
            "(\"c\" = 'NULL' OR \"c\" IS NULL)"
        );
    }

    #[test]
    fn quotes_are_doubled_in_values_and_names() {
        assert_eq!(
            ExplorerFilterState::format_equality_clause("na\"me", &set(&[Some("O'Hare")])),
            "\"na\"\"me\" = 'O''Hare'"
        );
        assert_eq!(
            ExplorerFilterState::format_equality_clause("c", &set(&[Some("")])),
            "\"c\" = ''"
        );
    }

    #[test]
    fn a_second_click_on_a_value_lets_it_go_and_the_last_frees_the_column() {
        let mut state = ExplorerFilterState::default();
        state.toggle_value("iata", Some("\\N".into()));
        state.toggle_value("iata", Some("LHR".into()));
        assert_eq!(
            state.column_sql("iata").as_deref(),
            Some("\"iata\" IN ('LHR', '\\N')")
        );
        state.toggle_value("iata", Some("\\N".into()));
        assert_eq!(
            state.column_sql("iata").as_deref(),
            Some("\"iata\" = 'LHR'")
        );
        state.toggle_value("iata", Some("LHR".into()));
        assert!(state.is_empty());
        assert!(!state.filters("iata"));
    }

    #[test]
    fn columns_combine_with_and_and_a_column_leaves_its_own_out() {
        let mut state = ExplorerFilterState::default();
        state.toggle_value("iata", Some("\\N".into()));
        state.set_range("altitude", numeric_range("altitude", 0.0, 500.0, false));
        assert_eq!(
            state.combined_sql(None, None).as_deref(),
            Some("\"altitude\" >= 0 AND \"altitude\" < 500 AND \"iata\" = '\\N'")
        );
        assert_eq!(
            state.sql_excluding_column("iata", None, None).as_deref(),
            Some("\"altitude\" >= 0 AND \"altitude\" < 500")
        );
        assert_eq!(
            state
                .sql_excluding_column("altitude", None, None)
                .as_deref(),
            Some("\"iata\" = '\\N'")
        );
        // A column with no filter is drawn over every condition.
        assert_eq!(
            state.sql_excluding_column("country", None, None),
            state.combined_sql(None, None)
        );
    }

    #[test]
    fn the_grid_s_where_and_a_brush_are_each_kept_whole() {
        let mut state = ExplorerFilterState::default();
        state.toggle_value("iata", Some("LHR".into()));
        assert_eq!(
            state
                .combined_sql(Some("a = 1 OR b = 2"), Some("(lat > 5)"))
                .as_deref(),
            Some("(a = 1 OR b = 2) AND (lat > 5) AND \"iata\" = 'LHR'")
        );
        assert_eq!(
            state
                .sql_excluding_column("iata", Some("a = 1 OR b = 2"), None)
                .as_deref(),
            Some("a = 1 OR b = 2")
        );
        assert_eq!(
            ExplorerFilterState::default().combined_sql(Some("  "), None),
            None
        );
    }

    #[test]
    fn a_pair_of_parentheses_that_does_not_span_the_text_does_not_enclose_it() {
        assert!(enclosed("(a = 1 OR b = 2)"));
        assert!(!enclosed("(a = 1) OR (b = 2)"));
        assert!(enclosed("(a = ')' OR b = 2)"));
        assert!(!enclosed("a = 1"));
    }

    #[test]
    fn temporal_bounds_are_spelled_for_the_column_s_type() {
        let day = 86_400_000_000i64;
        assert_eq!(
            temporal_range("seen", "TIMESTAMP", 0, day, false).sql,
            "\"seen\" >= TIMESTAMP '1970-01-01 00:00:00.000000' AND \"seen\" < TIMESTAMP '1970-01-02 00:00:00.000000'"
        );
        assert_eq!(
            temporal_range("seen", "TIMESTAMP WITH TIME ZONE", 0, day, true).sql,
            "\"seen\" >= TIMESTAMPTZ '1970-01-01 00:00:00.000000+00' AND \"seen\" <= TIMESTAMPTZ '1970-01-02 00:00:00.000000+00'"
        );
        assert_eq!(
            temporal_range("at", "TIME", 3_600_000_000, 3_661_500_000, true).sql,
            "\"at\" >= TIME '01:00:00.000000' AND \"at\" <= TIME '01:01:01.500000'"
        );
    }

    #[test]
    fn struct_field_filters_quote_each_path_segment_separately() {
        let path = vec!["category".to_string(), "name".to_string()];
        let num_path = vec!["look ups".to_string(), "a\"b".to_string()];
        let mut state = ExplorerFilterState::default();
        state.toggle_value_with_path("category.name", &path, Some("Beverages".into()));
        state.set_range_with_path(
            "look ups.a\"b",
            &num_path,
            numeric_range_path("look ups.a\"b", &num_path, 1.0, 5.0, true),
        );
        assert_eq!(state.sql_path_of("category.name"), path.as_slice());
        assert_eq!(
            state.column_sql("category.name").as_deref(),
            Some("\"category\".\"name\" = 'Beverages'")
        );
        assert_eq!(
            state.column_sql("look ups.a\"b").as_deref(),
            Some("\"look ups\".\"a\"\"b\" >= 1 AND \"look ups\".\"a\"\"b\" <= 5")
        );
        state.clear_column("category.name");
        assert!(state.sql_path_of("category.name").is_empty());
    }
}

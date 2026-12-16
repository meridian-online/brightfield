//! **The one order a table's columns are listed in.**
//!
//! The grid's column list and its heading strip read the same order, so a
//! click on a heading and the list it reorders cannot disagree. This module is
//! pure: it takes the profiles and a [`GridSort`] and answers indices into the
//! profiles, with no window state in it.
//!
//! Median and Range compare columns of one kind with each other: numeric
//! columns first, then dates and timestamps, then times of day, then text.
//! A column of none of those kinds
//! has no value to compare and sorts last in either direction. Descending
//! reverses the order inside each kind and the order of the kinds, never the
//! source order of ties.

use std::borrow::Borrow;
use std::cmp::Ordering;

use brightfield_engine::ColumnProfile;
use brightfield_workbench::persist::{GridSort, SortField};

/// What a column is compared by under Median or Range: its kind, then its
/// value inside the kind.
#[derive(Debug, Clone, PartialEq)]
enum Key {
    Number(f64),
    Date(String),
    Time(String),
    Text(String),
}

impl Key {
    fn kind(&self) -> u8 {
        match self {
            Self::Number(_) => 0,
            Self::Date(_) => 1,
            Self::Time(_) => 2,
            Self::Text(_) => 3,
        }
    }

    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Date(a), Self::Date(b))
            | (Self::Time(a), Self::Time(b))
            | (Self::Text(a), Self::Text(b)) => a.cmp(b),
            _ => self.kind().cmp(&other.kind()),
        }
    }
}

/// A temporal value's key: a time of day is a kind of its own, since its
/// text has no year and would scatter among dates.
fn temporal_key(column: &ColumnProfile, value: String) -> Key {
    let type_name = column.type_name.to_uppercase();
    if type_name == "TIME" || type_name.starts_with("TIME ") || type_name == "TIMETZ" {
        Key::Time(value)
    } else {
        Key::Date(value)
    }
}

/// The median the column is ordered by, or `None` when it has no value.
fn median_key(column: &ColumnProfile) -> Option<Key> {
    if let Some(moments) = &column.moments {
        return (!moments.median.is_nan()).then_some(Key::Number(moments.median));
    }
    if let Some(temporal) = &column.temporal {
        return Some(temporal_key(column, temporal.median.clone()));
    }
    column.top.as_ref().map(|top| Key::Text(top.to_lowercase()))
}

/// The lowest value the column is ordered by under Range, or `None`.
fn range_key(column: &ColumnProfile) -> Option<Key> {
    if let Some(moments) = &column.moments {
        return (!moments.min.is_nan()).then_some(Key::Number(moments.min));
    }
    if column.temporal.is_some() {
        return column.min.clone().map(|min| temporal_key(column, min));
    }
    column.top.as_ref().map(|top| Key::Text(top.to_lowercase()))
}

/// The share of the column's rows that hold a value valid for its FineType
/// type when `invalid` of its values fail it; `None` for no rows.
fn valid_share(column: &ColumnProfile, invalid: u64) -> Option<f64> {
    let rows = column.non_null + column.nulls;
    #[allow(clippy::cast_precision_loss)]
    (rows > 0).then(|| column.non_null.saturating_sub(invalid) as f64 / rows as f64)
}

/// Orders by an optional key: a column with no key goes last either way, and
/// the others are compared, reversed when `descending`.
fn by_key<K>(
    count: usize,
    descending: bool,
    key: impl Fn(usize) -> Option<K>,
    compare: impl Fn(&K, &K) -> Ordering,
) -> Vec<usize> {
    let keys: Vec<Option<K>> = (0..count).map(key).collect();
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_by(|&a, &b| match (&keys[a], &keys[b]) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => {
            let ordering = compare(x, y);
            if descending {
                ordering.reverse()
            } else {
                ordering
            }
        }
    });
    order
}

/// The indices of `columns` in the order `sort` asks for. Ties keep source
/// order, in both directions. Valid counts a column's failed values as
/// [`crate::receipt::invalid_values`] reads them off its profile.
#[must_use]
pub fn ordered<P: Borrow<ColumnProfile>>(columns: &[P], sort: GridSort) -> Vec<usize> {
    ordered_counting(columns, sort, |i| {
        crate::receipt::invalid_values(columns[i].borrow())
    })
}

/// [`ordered`], with the failed values of column `i` counted by `invalid(i)`
/// rather than read off its profile: a profile measured over a filter's rows
/// carries no type check, so its caller knows the count and the profile does
/// not.
#[must_use]
pub fn ordered_counting<P: Borrow<ColumnProfile>>(
    columns: &[P],
    sort: GridSort,
    invalid: impl Fn(usize) -> u64,
) -> Vec<usize> {
    let descending = sort.descending;
    let at = |i: usize| -> &ColumnProfile { columns[i].borrow() };
    let count = columns.len();
    match sort.field {
        SortField::Index => {
            let mut order: Vec<usize> = (0..count).collect();
            if descending {
                order.reverse();
            }
            order
        }
        SortField::Name => by_key(
            count,
            descending,
            |i| Some(at(i).name.to_lowercase()),
            |a, b| a.cmp(b),
        ),
        SortField::Valid => by_key(
            count,
            descending,
            |i| valid_share(at(i), invalid(i)),
            |a, b| a.total_cmp(b),
        ),
        SortField::Median => by_key(count, descending, |i| median_key(at(i)), Key::compare),
        SortField::Range => by_key(count, descending, |i| range_key(at(i)), Key::compare),
        SortField::Distinct => by_key(count, descending, |i| Some(at(i).distinct), |a, b| a.cmp(b)),
    }
}

/// The sort a click on `field`'s heading leaves: the same field flips its
/// direction, and another field starts ascending.
#[must_use]
pub fn clicked(current: GridSort, field: SortField) -> GridSort {
    if current.field == field {
        GridSort {
            field,
            descending: !current.descending,
        }
    } else {
        GridSort {
            field,
            descending: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::{ColumnMoments, Distribution};

    fn column(name: &str) -> ColumnProfile {
        ColumnProfile {
            name: name.to_string(),
            type_name: "VARCHAR".to_string(),
            non_null: 10,
            nulls: 0,
            distinct: 3,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::NotAsked,
            temporal: None,
            top: None,
            example: None,
            moments: None,
            distinct_approximate: false,
            top_values: Vec::new(),
        }
    }

    fn number(name: &str, median: f64, min: f64) -> ColumnProfile {
        let mut c = column(name);
        c.moments = Some(ColumnMoments {
            mean: median,
            median,
            upper_quartile: None,
            p5: None,
            lower_quartile: None,
            p95: None,
            skew: None,
            sd: None,
            distinct: 3,
            min,
            max: median + 1.0,
            distribution: Distribution::Values(Vec::new()),
        });
        c
    }

    fn date(name: &str, median: &str, min: &str) -> ColumnProfile {
        let mut c = column(name);
        c.min = Some(min.to_string());
        c.temporal = Some(brightfield_engine::profile::TemporalQuantiles {
            p5: min.to_string(),
            p25: min.to_string(),
            median: median.to_string(),
            p75: median.to_string(),
            p95: median.to_string(),
            distribution: None,
        });
        c
    }

    fn time(name: &str, median: &str) -> ColumnProfile {
        let mut c = date(name, median, median);
        c.type_name = "TIME".to_string();
        c
    }

    fn text(name: &str, top: &str) -> ColumnProfile {
        let mut c = column(name);
        c.top = Some(top.to_string());
        c
    }

    fn sort(field: SortField, descending: bool) -> GridSort {
        GridSort { field, descending }
    }

    fn names(columns: &[ColumnProfile], order: &[usize]) -> Vec<String> {
        order.iter().map(|&i| columns[i].name.clone()).collect()
    }

    #[test]
    fn index_ascending_is_source_order() {
        let columns = vec![column("b"), column("a"), column("c")];
        assert_eq!(ordered(&columns, GridSort::default()), vec![0, 1, 2]);
        assert_eq!(
            ordered(&columns, sort(SortField::Index, true)),
            vec![2, 1, 0]
        );
    }

    #[test]
    fn a_second_click_reverses() {
        let once = clicked(GridSort::default(), SortField::Name);
        let twice = clicked(once, SortField::Name);
        assert_eq!(twice, sort(SortField::Name, true));
        assert_eq!(
            clicked(twice, SortField::Name),
            sort(SortField::Name, false)
        );
    }

    #[test]
    fn a_new_field_starts_ascending() {
        let current = sort(SortField::Name, true);
        assert_eq!(
            clicked(current, SortField::Valid),
            sort(SortField::Valid, false)
        );
    }

    #[test]
    fn median_groups_numbers_then_dates_then_text() {
        let columns = vec![
            text("t_b", "Zed"),
            date("d_late", "2024-07-01", "2024-01-01"),
            number("n_big", 50.0, 1.0),
            text("t_a", "apple"),
            number("n_small", 5.0, 0.0),
            date("d_early", "2020-01-01", "2019-01-01"),
        ];
        let order = ordered(&columns, sort(SortField::Median, false));
        assert_eq!(
            names(&columns, &order),
            ["n_small", "n_big", "d_early", "d_late", "t_a", "t_b"]
        );
        let order = ordered(&columns, sort(SortField::Median, true));
        assert_eq!(
            names(&columns, &order),
            ["t_b", "t_a", "d_late", "d_early", "n_big", "n_small"]
        );
    }

    #[test]
    fn times_of_day_sit_together_after_the_dates() {
        let columns = vec![
            time("late", "23:00:00"),
            date("d", "2020-01-01", "2019-01-01"),
            time("noon", "12:30:00"),
            text("t", "x"),
        ];
        let order = ordered(&columns, sort(SortField::Median, false));
        assert_eq!(names(&columns, &order), ["d", "noon", "late", "t"]);
    }

    #[test]
    fn range_orders_by_the_lowest_value_within_a_kind() {
        let columns = vec![
            number("n_high", 9.0, 8.0),
            date("d", "2024-07-01", "2024-01-01"),
            number("n_low", 9.0, -3.0),
        ];
        let order = ordered(&columns, sort(SortField::Range, false));
        assert_eq!(names(&columns, &order), ["n_low", "n_high", "d"]);
    }

    #[test]
    fn columns_with_no_median_sort_last_both_ways() {
        let mut nan = number("nan", 0.0, 0.0);
        nan.moments.as_mut().unwrap().median = f64::NAN;
        let columns = vec![
            column("none_a"),
            number("n2", 2.0, 0.0),
            nan,
            number("n1", 1.0, 0.0),
            column("none_b"),
        ];
        let up = ordered(&columns, sort(SortField::Median, false));
        assert_eq!(
            names(&columns, &up),
            ["n1", "n2", "none_a", "nan", "none_b"]
        );
        let down = ordered(&columns, sort(SortField::Median, true));
        assert_eq!(
            names(&columns, &down),
            ["n2", "n1", "none_a", "nan", "none_b"]
        );
    }

    #[test]
    fn valid_sorts_by_non_null_share() {
        let mut half = column("half");
        half.non_null = 5;
        half.nulls = 5;
        let mut empty = column("empty");
        empty.non_null = 0;
        empty.nulls = 0;
        let mut few = column("few");
        few.non_null = 1;
        few.nulls = 9;
        let columns = vec![column("full"), half, empty, few];
        let up = ordered(&columns, sort(SortField::Valid, false));
        assert_eq!(names(&columns, &up), ["few", "half", "full", "empty"]);
        let down = ordered(&columns, sort(SortField::Valid, true));
        assert_eq!(names(&columns, &down), ["full", "half", "few", "empty"]);
    }

    #[test]
    fn distinct_orders_by_distinct_count_with_ties_in_source_order() {
        let mut many = column("many");
        many.distinct = 900;
        let mut few = column("few");
        few.distinct = 2;
        let mut also_few = column("also_few");
        also_few.distinct = 2;
        let columns = vec![many, few, also_few];
        let up = ordered(&columns, sort(SortField::Distinct, false));
        assert_eq!(names(&columns, &up), ["few", "also_few", "many"]);
        let down = ordered(&columns, sort(SortField::Distinct, true));
        assert_eq!(names(&columns, &down), ["many", "few", "also_few"]);
    }

    #[test]
    fn valid_can_count_failures_the_caller_supplies() {
        let columns = vec![column("clean"), column("failing")];
        let invalid = [0, 4];
        let up = ordered_counting(&columns, sort(SortField::Valid, false), |i| invalid[i]);
        assert_eq!(names(&columns, &up), ["failing", "clean"]);
    }

    #[test]
    fn name_ignores_case() {
        let columns = vec![column("beta"), column("Alpha"), column("gamma")];
        let order = ordered(&columns, sort(SortField::Name, false));
        assert_eq!(names(&columns, &order), ["Alpha", "beta", "gamma"]);
    }

    #[test]
    fn ties_keep_source_order() {
        let columns = vec![column("b"), column("B"), column("a"), column("A")];
        let up = ordered(&columns, sort(SortField::Name, false));
        assert_eq!(names(&columns, &up), ["a", "A", "b", "B"]);
        let down = ordered(&columns, sort(SortField::Name, true));
        assert_eq!(names(&columns, &down), ["b", "B", "a", "A"]);
    }
}

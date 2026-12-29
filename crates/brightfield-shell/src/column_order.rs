//! **The one order a table's columns are listed in.**
//!
//! The Columns tab's sort words and the list they reorder read the same
//! order, so a click on a word and the list cannot disagree. This module is
//! pure: it takes the profiles and a [`GridSort`] and answers indices into the
//! profiles, with no window state in it.

use std::borrow::Borrow;
use std::cmp::Ordering;

use brightfield_engine::ColumnProfile;
use brightfield_workbench::persist::{GridSort, SortField};

/// The share of the column's rows that hold a value valid for its FineType
/// type when `invalid` of its values fail it; `None` for no rows.
fn valid_share(column: &ColumnProfile, invalid: u64) -> Option<f64> {
    let rows = column.non_null + column.nulls;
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
/// order, in both directions. Valid counts the failed values of column `i` as
/// `invalid(i)`, rather than reading them off its profile: a profile measured
/// over a filter's rows carries no type check, so its caller knows the count
/// and the profile does not.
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
        SortField::Distinct => by_key(count, descending, |i| Some(at(i).distinct), |a, b| a.cmp(b)),
    }
}

/// The sort a click on `field`'s word leaves: the same field flips its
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
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    fn ordered(columns: &[ColumnProfile], sort: GridSort) -> Vec<usize> {
        ordered_counting(columns, sort, |i| {
            crate::receipt::invalid_values(&columns[i])
        })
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

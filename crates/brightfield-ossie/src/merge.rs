//! Folding a fresh discovery into the model the analyst has been editing.

use crate::edit::unique_name;
use crate::{Dataset, DecidedBy, Model, Relationship};

pub(crate) fn same_join(a: &Relationship, b: &Relationship) -> bool {
    a.from == b.from
        && a.from_columns == b.from_columns
        && a.to == b.to
        && a.to_columns == b.to_columns
}

/// Fold `proposed`, a fresh discovery, into `current`.
///
/// Whatever `current` holds as the analyst's stays exactly as it is, and a join the
/// analyst dropped is not proposed back. What `current` holds as Dovetail's takes
/// `proposed`'s value; a Dovetail join `proposed` no longer finds is removed. A
/// dataset the analyst decided is kept whole, fields included. A combination of tables the analyst
/// keeps apart is not proposed back either (`without_split_combinations`). A dataset `proposed` doesn't mention stays: discovery never deletes the analyst's tables.
pub fn merge_discovery(current: &Model, proposed: &Model) -> Model {
    let proposed = &without_split_combinations(current, proposed);
    let mut out = current.clone();
    out.meta.skipped_sources = proposed.meta.skipped_sources.clone();
    // The pass describes the data the proposal was measured on, so it replaces the model's.
    // The generator stays the caller's own.
    out.meta.pass.clone_from(&proposed.meta.pass);
    out.meta.typing.clone_from(&proposed.meta.typing);
    out.meta.sample_rows = proposed.meta.sample_rows;
    // Key by key, so a key the proposal does not write, such as one a newer Brightfield or an
    // earlier pass put there, is not lost; the proposal's own keys win.
    for (key, value) in &proposed.meta.other {
        out.meta.other.insert(key.clone(), value.clone());
    }

    let mut datasets = Vec::new();
    for cur in &current.datasets {
        let next = match proposed.datasets.iter().find(|d| d.name == cur.name) {
            Some(prop) if cur.meta.decided_by == DecidedBy::Dovetail => merge_dataset(cur, prop),
            _ => cur.clone(),
        };
        datasets.push(next);
    }
    for prop in &proposed.datasets {
        if !current.datasets.iter().any(|d| d.name == prop.name) {
            datasets.push(prop.clone());
        }
    }
    out.datasets = datasets;

    let mut relationships = Vec::new();
    for cur in &current.relationships {
        if cur.meta.decided_by == DecidedBy::Analyst {
            relationships.push(cur.clone());
        } else if let Some(prop) = proposed.relationships.iter().find(|p| same_join(cur, p)) {
            let mut carried = prop.clone();
            carried.name = cur.name.clone();
            relationships.push(carried);
        }
    }
    for prop in &proposed.relationships {
        let known = current.relationships.iter().any(|c| same_join(c, prop));
        let rejected = current
            .meta
            .rejected
            .iter()
            .any(|r| r.meta.decided_by == DecidedBy::Analyst && same_join(r, prop));
        if !known && !rejected {
            let mut added = prop.clone();
            added.name = unique_name(&added.name, &relationships, &current.meta.rejected);
            relationships.push(added);
        }
    }
    // A fold rests on a join; keep the one `current` has if discovery would leave none.
    for d in &out.datasets {
        let Some(host) = &d.meta.folded_into else {
            continue;
        };
        let between = |r: &Relationship| {
            (r.from == d.name && r.to == *host) || (r.from == *host && r.to == d.name)
        };
        if !relationships.iter().any(between) {
            relationships.extend(current.relationships.iter().filter(|r| between(r)).cloned());
        }
    }
    out.relationships = relationships;
    out
}

/// `proposed` without each combination `current` does not hold and has a part of standing alone by
/// the analyst's decision, as [`crate::Edit::Split`] leaves them: taking it would read that part's
/// rows into two tables. The joins to it go too, and what the proposal combined or folded into it
/// stands alone.
fn without_split_combinations(current: &Model, proposed: &Model) -> Model {
    let apart = |part: &String| {
        current.datasets.iter().any(|d| {
            d.name == *part
                && d.meta.decided_by == DecidedBy::Analyst
                && d.meta.combined_into.is_none()
        })
    };
    let split: Vec<String> = proposed
        .datasets
        .iter()
        .filter(|d| !current.datasets.iter().any(|c| c.name == d.name))
        .filter(|d| {
            d.meta
                .combination
                .as_ref()
                .is_some_and(|c| c.parts.iter().any(apart))
        })
        .map(|d| d.name.clone())
        .collect();
    let mut out = proposed.clone();
    if split.is_empty() {
        return out;
    }
    let gone = |name: &Option<String>| name.as_ref().is_some_and(|n| split.contains(n));
    out.datasets.retain(|d| !split.contains(&d.name));
    out.relationships
        .retain(|r| !split.contains(&r.from) && !split.contains(&r.to));
    for d in &mut out.datasets {
        if gone(&d.meta.combined_into) {
            d.meta.combined_into = None;
            // Copied from the combination, and measured on its rows rather than this part's.
            d.meta.role_scores = None;
            d.meta.role_evidence.clear();
        }
        if gone(&d.meta.folded_into) {
            d.meta.folded_into = None;
            d.meta.fold_column = None;
        }
    }
    out
}

/// A Dovetail dataset takes `proposed`, except its analyst-settled fields, and
/// keeps what the analyst set on it that no pass should undo: an exclusion.
fn merge_dataset(cur: &Dataset, prop: &Dataset) -> Dataset {
    let mut out = prop.clone();
    out.meta.excluded = cur.meta.excluded;
    for field in &mut out.fields {
        if let Some(mine) = cur
            .fields
            .iter()
            .find(|f| f.name == field.name && f.meta.decided_by == DecidedBy::Analyst)
        {
            *field = mine.clone();
        }
    }
    for mine in &cur.fields {
        if mine.meta.decided_by == DecidedBy::Analyst
            && !out.fields.iter().any(|f| f.name == mine.name)
        {
            out.fields.push(mine.clone());
        }
    }
    out
}

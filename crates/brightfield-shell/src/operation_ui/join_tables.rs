//! `join-tables` in the window: the table in front joined to a second table
//! picked in the spine, on keys proposed from what Brightfield knows, and shaped
//! in a small form in the inspector's Operation section.
//!
//! It starts from `&` on a cell, from "Join tables on a key" on a column
//! header's menu, or from the palette, and each of them opens the spine's pick
//! first, with the related tables marked. Once a table is taken, keys are
//! proposed in this order:
//!
//! 1. a relationship the Protocol's model holds between the two tables: the
//!    same names on both sides become `using`, and otherwise `condition` is
//!    `<table>.<a> = <other>.<b>` for each pair of columns, joined by `AND`;
//! 2. otherwise, once the warm preview connection opens, candidate column pairs
//!    with compatible storage families are sampled and ranked by sampled
//!    distinct-value overlap, parent uniqueness, and semantic-type agreement
//!    ([`rank_join_keys`]). Pairs with near-zero overlap are rejected rather
//!    than falling back blindly to a same-name trap such as `ON name`.
//!
//! When no candidate has meaningful overlap, the form opens with no key set so
//! both key fields stay empty and editable. `kind` is left unset, so the join
//! is arc's default, `left`.
//!
//! The form holds the kind, as arc's seven words; the keys, as a list of
//! column names when the tables share them and as a condition otherwise, each
//! replacing the other when typed; the prefix the other table's columns take,
//! `<other>_` until one is typed, which `semi` and `anti` joins, keeping the
//! table's columns alone, do not offer; and a line that reads the join as SQL,
//! such as `left join by_age using (house_age)`, with the count of the columns
//! the preview adds while the join is first made. Each change re-reads the rows, and Enter keeps the step,
//! named for the table joined (`<table>_joined_<other>`).

use std::collections::BTreeMap;

use brightfield_engine::{JoinColumnStats, JoinSampleStats};
use brightfield_ossie::Model;
use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

/// arc's kinds of join, in the order it lists them; the first is its default.
const KINDS: [&str; 7] = ["left", "inner", "right", "full", "semi", "anti", "cross"];

/// The id of the form's field for the columns the join is on.
pub const USING_FIELD: &str = "join-tables-using";

/// The id of the form's field for the join's condition.
pub const CONDITION_FIELD: &str = "join-tables-condition";

/// The id of the form's field for the prefix the other table's columns take.
pub const PREFIX_FIELD: &str = "join-tables-prefix";

/// The keys a join is proposed on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Keys {
    /// Columns both tables hold under the same name, given bare.
    Using(Vec<String>),
    /// A condition naming both tables, as SQL.
    Condition(String),
}

/// Known metadata for one column of a table being joined.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JoinColumnMeta {
    /// Column name as the table spells it.
    pub name: String,
    /// Full FineType semantic label when known (for example `geography.location.country`).
    pub finetype: Option<String>,
    /// Whether the Protocol's model marks this column as a single-column primary key.
    pub is_primary_key: bool,
}

/// Inputs gathered when opening `join-tables` without an existing model
/// relationship, handed to the warm preview worker to rank candidate join keys.
#[derive(Clone, Debug)]
pub struct JoinKeySeed {
    /// Table in front (left side of the join).
    pub left_table: String,
    /// Table picked in the spine (right side of the join).
    pub right_table: String,
    /// Column the grid cursor or header menu started on, when any.
    pub cursor_column: Option<String>,
    /// Visible columns and metadata for `left_table`, in table order.
    pub left_columns: Vec<JoinColumnMeta>,
    /// Visible columns and metadata for `right_table`, in table order.
    pub right_columns: Vec<JoinColumnMeta>,
    /// Table and column names as DuckDB SQL spells them.
    pub spelled: BTreeMap<String, String>,
}

impl JoinKeySeed {
    /// Spell `name` as DuckDB SQL spells it, quoting names not pre-spelled.
    #[must_use]
    pub fn quote(&self, name: &str) -> String {
        self.spelled
            .get(name)
            .cloned()
            .unwrap_or_else(|| format!("\"{}\"", name.replace('"', "\"\"")))
    }

    /// Visible column names on the left table, in table order.
    #[must_use]
    pub fn left_column_names(&self) -> Vec<String> {
        self.left_columns.iter().map(|c| c.name.clone()).collect()
    }

    /// Visible column names on the right table, in table order.
    #[must_use]
    pub fn right_column_names(&self) -> Vec<String> {
        self.right_columns.iter().map(|c| c.name.clone()).collect()
    }

    /// Left column names carrying a primary-key hint, semantic label, or cursor focus.
    #[must_use]
    pub fn left_priority_columns(&self) -> Vec<String> {
        self.left_columns
            .iter()
            .filter(|c| {
                c.is_primary_key
                    || c.finetype
                        .as_deref()
                        .is_some_and(|label| !is_generic_representation_label(label))
                    || self
                        .cursor_column
                        .as_deref()
                        .is_some_and(|cur| cur.eq_ignore_ascii_case(&c.name))
            })
            .map(|c| c.name.clone())
            .collect()
    }

    /// Right column names carrying a primary-key hint or specific semantic label.
    #[must_use]
    pub fn right_priority_columns(&self) -> Vec<String> {
        self.right_columns
            .iter()
            .filter(|c| {
                c.is_primary_key
                    || c.finetype
                        .as_deref()
                        .is_some_and(|label| !is_generic_representation_label(label))
            })
            .map(|c| c.name.clone())
            .collect()
    }

    /// Column pairs `(left, right)` sharing a specific semantic label.
    #[must_use]
    pub fn semantic_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        for left in &self.left_columns {
            let Some(l_label) = left.finetype.as_deref() else {
                continue;
            };
            if is_generic_representation_label(l_label) {
                continue;
            }
            for right in &self.right_columns {
                if right
                    .finetype
                    .as_deref()
                    .is_some_and(|r_label| semantic_agreement(Some(l_label), Some(r_label)) >= 0.8)
                {
                    pairs.push((left.name.clone(), right.name.clone()));
                }
            }
        }
        pairs
    }
}

/// Minimum directional distinct-value containment (`max(left_in_right, right_in_left)`)
/// required before a candidate pair can be pre-selected as a default join key.
const MIN_CONTAINMENT: f64 = 0.15;

/// Minimum composite score required to pre-select a candidate pair.
const MIN_COMPOSITE_SCORE: f64 = 0.15;

/// Minimum bidirectional overlap (`min(left_in_right, right_in_left)`) required
/// for uncorroborated integer and temporal pairs that do not match a
/// key-named-to-unique-parent foreign-key shape, preventing low-cardinality
/// measures (such as `units` in 1..12 or `age` in 18..90) from falsely
/// matching a wider unique `id` range.
const MIN_UNCORROBORATED_BIDIRECTIONAL: f64 = 0.25;

/// Minimum parent uniqueness (`max(left_u, right_u)`) required before an
/// uncorroborated pair (no shared name, no specific semantic match, no FK
/// table-stem match) can be pre-selected, preventing low-cardinality flag or
/// rating columns (such as `'Y'/'N'` or `1..5`) from multiplying rows.
const MIN_UNCORROBORATED_PARENT_UNIQUENESS: f64 = 0.80;

/// Minimum matched distinct values required for an alias foreign-key column
/// (ending in `_id` or `_key`, without matching the parent table's stem) to
/// bypass the bidirectional floor into a unique parent, rejecting small
/// lookup/status codes (`store_id` 1..20, `status_code` 200..503) packed
/// inside a dense unique `id` range.
const MIN_ALIAS_FK_DISTINCT: u64 = 25;

/// Simple lowercase singular stem of a table name (`customers` -> `customer`,
/// `countries` -> `country`).
fn table_stem(table: &str) -> String {
    let lower = table.trim().to_ascii_lowercase();
    if let Some(stem) = lower.strip_suffix("ies") {
        if stem.len() >= 2 {
            return format!("{stem}y");
        }
    }
    if let Some(stem) = lower.strip_suffix('s') {
        if stem.len() >= 3 && !stem.ends_with('s') {
            return stem.to_string();
        }
    }
    lower
}

/// Whether `col` carries a foreign-key identifier suffix (`*_id` or `*_key`),
/// excluding bare `id` (primary key) and `*_code` (status/zip/error codes).
fn is_fk_suffix(col: &str) -> bool {
    let lower = col.trim().to_ascii_lowercase();
    (lower.ends_with("_id") && lower.len() > 3) || (lower.ends_with("_key") && lower.len() > 4)
}

/// Whether one side names the other table's stem as a foreign-key column
/// (for example `orders.customer_id` referencing `customers.id`).
fn fk_name_corroborated(
    left_table: &str,
    left_col: &str,
    right_table: &str,
    right_col: &str,
) -> bool {
    let references = |fk_col: &str, parent_table: &str, parent_col: &str| {
        let fk = fk_col.trim().to_ascii_lowercase();
        let parent = parent_col.trim().to_ascii_lowercase();
        let table = parent_table.trim().to_ascii_lowercase();
        let stem = table_stem(parent_table);
        let parent_is_key = parent == "id"
            || parent == "key"
            || parent == "code"
            || parent == format!("{stem}_id")
            || parent == format!("{table}_id")
            || parent == format!("{stem}_key")
            || parent == format!("{stem}_code");
        if !parent_is_key {
            return false;
        }
        fk == format!("{stem}_id")
            || fk == format!("{table}_id")
            || fk == format!("{stem}id")
            || fk == format!("{stem}_key")
            || fk == format!("{table}_key")
            || fk == format!("{stem}_code")
            || fk == format!("{table}_code")
    };
    references(left_col, right_table, right_col) || references(right_col, left_table, left_col)
}

/// Whether `label` is a generic FineType representation label (text, numeric, or
/// boolean) rather than a specific domain or identifier type.
fn is_generic_representation_label(label: &str) -> bool {
    let lower = label.trim().to_ascii_lowercase();
    lower.starts_with("representation.text.")
        || lower.starts_with("representation.numeric.")
        || lower.starts_with("representation.boolean.")
}

/// Semantic-type agreement between two optional FineType labels in `[-0.3, 1.0]`.
fn semantic_agreement(left: Option<&str>, right: Option<&str>) -> f64 {
    let (Some(a), Some(b)) = (
        left.map(str::trim).filter(|s| !s.is_empty()),
        right.map(str::trim).filter(|s| !s.is_empty()),
    ) else {
        return 0.0;
    };
    if a.eq_ignore_ascii_case(b) {
        return if is_generic_representation_label(a) {
            0.15
        } else {
            1.0
        };
    }
    if is_generic_representation_label(a) || is_generic_representation_label(b) {
        return 0.0;
    }
    let (a_low, b_low) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    for prefix in ["datetime.date.", "datetime.timestamp.", "datetime.time."] {
        if a_low.starts_with(prefix) && b_low.starts_with(prefix) {
            return 0.8;
        }
    }
    -0.3
}

fn uniqueness_ratio(stats: &JoinColumnStats) -> f64 {
    if stats.non_null_rows == 0 {
        0.0
    } else {
        (stats.distinct_count as f64 / stats.non_null_rows as f64).min(1.0)
    }
}

/// Rank candidate join-key pairs from `sampled` using sampled distinct-value
/// overlap, parent uniqueness, and semantic-type agreement from `seed`,
/// returning the winning `(left_column, right_column)` pair.
///
/// Returns `None` when no candidate pair achieves meaningful overlap (avoiding
/// near-zero-overlap same-name traps such as joining city names to country names).
#[must_use]
pub fn rank_join_key_pair(
    seed: &JoinKeySeed,
    sampled: &JoinSampleStats,
) -> Option<(String, String)> {
    if sampled.pairs.is_empty() {
        return None;
    }
    let left_meta: BTreeMap<String, (usize, &JoinColumnMeta)> = seed
        .left_columns
        .iter()
        .enumerate()
        .map(|(idx, c)| (c.name.to_ascii_lowercase(), (idx, c)))
        .collect();
    let right_meta: BTreeMap<String, (usize, &JoinColumnMeta)> = seed
        .right_columns
        .iter()
        .enumerate()
        .map(|(idx, c)| (c.name.to_ascii_lowercase(), (idx, c)))
        .collect();
    let left_stats: BTreeMap<String, &JoinColumnStats> = sampled
        .left_columns
        .iter()
        .map(|c| (c.name.to_ascii_lowercase(), c))
        .collect();
    let right_stats: BTreeMap<String, &JoinColumnStats> = sampled
        .right_columns
        .iter()
        .map(|c| (c.name.to_ascii_lowercase(), c))
        .collect();

    #[derive(Debug)]
    struct Scored {
        left_col: String,
        right_col: String,
        score: f64,
        overlap_score: f64,
        parent_uniqueness: f64,
        semantic_score: f64,
        same_name: bool,
        cursor_match: bool,
        left_idx: usize,
        right_idx: usize,
    }

    let mut best: Option<Scored> = None;

    for pair in &sampled.pairs {
        if pair.left_sampled == 0 || pair.right_sampled == 0 {
            continue;
        }
        let l_key = pair.left_column.to_ascii_lowercase();
        let r_key = pair.right_column.to_ascii_lowercase();
        let (Some(l_stat), Some(r_stat)) = (left_stats.get(&l_key), right_stats.get(&r_key)) else {
            continue;
        };
        if !l_stat.family.compatible_with(r_stat.family) {
            continue;
        }
        let left_in_right = pair.left_in_right as f64 / pair.left_sampled as f64;
        let right_in_left = pair.right_in_left as f64 / pair.right_sampled as f64;
        let containment = left_in_right.max(right_in_left);
        if containment < MIN_CONTAINMENT {
            continue;
        }
        let matched_distinct = pair.left_in_right.max(pair.right_in_left);
        let min_distinct = l_stat.distinct_count.min(r_stat.distinct_count);
        // Reject a single coincidental value match when both columns carry 3+
        // distinct values (such as Singapore matching across city and country names).
        if min_distinct >= 3 && matched_distinct < 2 {
            continue;
        }
        // Reject a constant multi-row column accidentally matching one value of
        // a multi-value column on the other side.
        if matched_distinct == 1 {
            let left_const =
                l_stat.distinct_count == 1 && l_stat.non_null_rows > 1 && r_stat.distinct_count > 1;
            let right_const =
                r_stat.distinct_count == 1 && r_stat.non_null_rows > 1 && l_stat.distinct_count > 1;
            if left_const || right_const {
                continue;
            }
        }

        let bidirectional = left_in_right.min(right_in_left);

        let left_u = uniqueness_ratio(l_stat);
        let right_u = uniqueness_ratio(r_stat);
        let parent_uniqueness = left_u.max(right_u);
        let right_unique_bonus = if right_u >= 0.99 { 0.05 } else { 0.0 };

        let (left_idx, l_meta) = left_meta
            .get(&l_key)
            .map_or((usize::MAX, None), |(idx, m)| (*idx, Some(*m)));
        let (right_idx, r_meta) = right_meta
            .get(&r_key)
            .map_or((usize::MAX, None), |(idx, m)| (*idx, Some(*m)));

        let semantic_score = semantic_agreement(
            l_meta.and_then(|m| m.finetype.as_deref()),
            r_meta.and_then(|m| m.finetype.as_deref()),
        );
        let left_col = l_meta.map_or_else(|| pair.left_column.clone(), |m| m.name.clone());
        let right_col = r_meta.map_or_else(|| pair.right_column.clone(), |m| m.name.clone());
        let same_name = left_col.eq_ignore_ascii_case(&right_col);
        let fk_named =
            fk_name_corroborated(&seed.left_table, &left_col, &seed.right_table, &right_col);
        let corroborated = same_name || semantic_score >= 0.8 || fk_named;

        // Without name, semantic, or FK-stem corroboration, require at least
        // one side to be near-unique so low-cardinality flag/rating columns
        // sharing a small domain (`'Y'/'N'`, `1..5`) are not pre-selected.
        if !corroborated && parent_uniqueness < MIN_UNCORROBORATED_PARENT_UNIQUENESS {
            continue;
        }

        // Floating-point / decimal pairs require name or semantic corroboration
        // and bidirectional overlap so coincidental numeric ranges are never
        // pre-selected as join keys.
        if l_stat.family == brightfield_engine::JoinStorageFamily::Numeric
            && (!corroborated || bidirectional < MIN_CONTAINMENT)
        {
            continue;
        }
        // Uncorroborated integer and temporal pairs require either a symmetric
        // repeating-child alias foreign-key shape into a near-unique parent
        // (`*_id`/`*_key` repeating child with >= 90% child-to-parent
        // containment and >= 25 matched distinct values) or bidirectional
        // overlap above a floor, rejecting numeric measures (`units`, `age`),
        // status/zip codes (`status_code`), and two unique sequential primary
        // keys (`orders.id` vs `products.product_id`).
        let left_to_right_fk = right_u >= 0.95
            && left_u < 0.95
            && left_in_right >= 0.90
            && is_fk_suffix(&left_col)
            && matched_distinct >= MIN_ALIAS_FK_DISTINCT;
        let right_to_left_fk = left_u >= 0.95
            && right_u < 0.95
            && right_in_left >= 0.90
            && is_fk_suffix(&right_col)
            && matched_distinct >= MIN_ALIAS_FK_DISTINCT;
        let key_into_unique_parent = left_to_right_fk || right_to_left_fk;
        if !corroborated
            && !key_into_unique_parent
            && !matches!(
                l_stat.family,
                brightfield_engine::JoinStorageFamily::Text
                    | brightfield_engine::JoinStorageFamily::Uuid
            )
            && bidirectional < MIN_UNCORROBORATED_BIDIRECTIONAL
        {
            continue;
        }

        let overlap_score = if left_u >= 0.95 && right_u < 0.95 {
            0.55 * right_in_left + 0.25 * containment + 0.20 * bidirectional
        } else if right_u >= 0.95 {
            0.55 * left_in_right + 0.25 * containment + 0.20 * bidirectional
        } else {
            0.65 * containment + 0.35 * bidirectional
        };

        let name_bonus = if fk_named {
            0.15
        } else if (key_into_unique_parent && !same_name)
            || (same_name && !left_col.eq_ignore_ascii_case("id"))
        {
            0.06
        } else {
            0.0
        };
        let cursor_match = seed
            .cursor_column
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(&left_col));
        let cursor_bonus = if cursor_match { 0.04 } else { 0.0 };
        let pk_bonus = if l_meta.is_some_and(|m| m.is_primary_key)
            || r_meta.is_some_and(|m| m.is_primary_key)
        {
            0.05
        } else {
            0.0
        };

        let score = 0.45 * overlap_score
            + 0.25 * parent_uniqueness
            + 0.25 * semantic_score
            + right_unique_bonus
            + name_bonus
            + cursor_bonus
            + pk_bonus;
        if score < MIN_COMPOSITE_SCORE {
            continue;
        }

        let candidate = Scored {
            left_col,
            right_col,
            score,
            overlap_score,
            parent_uniqueness,
            semantic_score,
            same_name,
            cursor_match,
            left_idx,
            right_idx,
        };
        let beats = match &best {
            None => true,
            Some(prev) => {
                let cmp_f64 = |a: f64, b: f64| {
                    if (a - b).abs() <= 1e-9 {
                        std::cmp::Ordering::Equal
                    } else {
                        a.total_cmp(&b)
                    }
                };
                cmp_f64(candidate.score, prev.score)
                    .then_with(|| cmp_f64(candidate.overlap_score, prev.overlap_score))
                    .then_with(|| cmp_f64(candidate.parent_uniqueness, prev.parent_uniqueness))
                    .then_with(|| cmp_f64(candidate.semantic_score, prev.semantic_score))
                    .then_with(|| candidate.same_name.cmp(&prev.same_name))
                    .then_with(|| candidate.cursor_match.cmp(&prev.cursor_match))
                    .then_with(|| prev.left_idx.cmp(&candidate.left_idx))
                    .then_with(|| prev.right_idx.cmp(&candidate.right_idx))
                    == std::cmp::Ordering::Greater
            }
        };
        if beats {
            best = Some(candidate);
        }
    }

    let winner = best?;
    Some((winner.left_col, winner.right_col))
}

/// Rank candidate join-key pairs from `sampled` using sampled distinct-value
/// overlap, parent uniqueness, and semantic-type agreement from `seed`.
///
/// Returns `None` when no candidate pair achieves meaningful overlap (avoiding
/// near-zero-overlap same-name traps such as joining city names to country names).
#[must_use]
pub fn rank_join_keys(seed: &JoinKeySeed, sampled: &JoinSampleStats) -> Option<Keys> {
    let (left_col, right_col) = rank_join_key_pair(seed, sampled)?;
    if left_col.eq_ignore_ascii_case(&right_col) && !left_col.contains(',') {
        Some(Keys::Using(vec![left_col]))
    } else {
        Some(Keys::Condition(format!(
            "{}.{} = {}.{}",
            seed.quote(&seed.left_table),
            seed.quote(&left_col),
            seed.quote(&seed.right_table),
            seed.quote(&right_col),
        )))
    }
}

/// Fallback key proposal used only when candidate sampling could not run (for
/// example because a table exceeded the preview file-size limit): preserves
/// the cursor column when the other table holds it, else the first shared
/// column name.
#[must_use]
pub fn fallback_unmeasured_keys(seed: &JoinKeySeed) -> Option<Keys> {
    let held = |col: &str| {
        seed.right_columns
            .iter()
            .any(|r| r.name.eq_ignore_ascii_case(col))
    };
    let chosen = seed
        .cursor_column
        .as_deref()
        .filter(|col| held(col))
        .or_else(|| {
            seed.left_columns
                .iter()
                .map(|c| c.name.as_str())
                .find(|col| held(col))
        })?;
    if !chosen.contains(',') {
        Some(Keys::Using(vec![chosen.to_string()]))
    } else {
        let right = seed
            .right_columns
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(chosen))
            .map_or(chosen, |r| r.name.as_str());
        Some(Keys::Condition(format!(
            "{}.{} = {}.{}",
            seed.quote(&seed.left_table),
            seed.quote(chosen),
            seed.quote(&seed.right_table),
            seed.quote(right),
        )))
    }
}

/// Apply proposed default keys onto an untouched `join-tables` draft.
pub fn apply_proposed_keys(draft: &mut Draft, keys: Option<Keys>) {
    match keys {
        Some(Keys::Using(columns)) => draft.set("using", columns.join(",")),
        Some(Keys::Condition(condition)) => draft.set("condition", condition),
        None => {}
    }
}

/// The keys `model` gives the join of `table` to `other`: the columns of the
/// first relationship it holds between the two, either way round.
fn keys_from_model(model: &Model, b: &Begin<'_>, table: &str, other: &str) -> Option<Keys> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let pairs: Vec<(&String, &String)> = model.relationships.iter().find_map(|r| {
        if same(&r.from, table) && same(&r.to, other) {
            Some(r.from_columns.iter().zip(&r.to_columns).collect())
        } else if same(&r.from, other) && same(&r.to, table) {
            Some(r.to_columns.iter().zip(&r.from_columns).collect())
        } else {
            None
        }
    })?;
    if pairs.is_empty() {
        return None;
    }
    if pairs.iter().all(|(mine, theirs)| same(mine, theirs)) {
        return Some(Keys::Using(
            pairs.iter().map(|(mine, _)| (*mine).clone()).collect(),
        ));
    }
    let q = b.quote;
    let condition = pairs
        .iter()
        .map(|(mine, theirs)| format!("{}.{} = {}.{}", q(table), q(mine), q(other), q(theirs)))
        .collect::<Vec<_>>()
        .join(" AND ");
    Some(Keys::Condition(condition))
}

/// The keys proposed synchronously when `join-tables` begins: only an existing
/// relationship in the Protocol's model. Without one, `begin` leaves both key
/// fields unset so the warm preview worker can rank candidates by parent
/// uniqueness, semantic-type agreement, and sampled distinct-value overlap
/// rather than falling back blindly to a same-name column.
fn proposed(b: &Begin<'_>, table: &str, other: &str) -> Option<Keys> {
    b.model
        .and_then(|model| keys_from_model(model, b, table, other))
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("join-tables")))?;
    let (other, _) = b.taken.first().ok_or_else(|| {
        format!(
            "{} needs a second table, picked in the sidebar.",
            super::title("join-tables")
        )
    })?;
    let mut draft = Draft::empty("join-tables");
    draft.on = Some(table.to_string());
    draft.reads = vec![("other".to_string(), other.clone())];
    apply_proposed_keys(&mut draft, proposed(b, table, other));
    Ok(draft)
}

/// The table the draft joins to, as it was taken.
fn other_of(draft: &Draft) -> &str {
    draft
        .reads
        .iter()
        .find(|(role, _)| role == "other")
        .map_or("", |(_, table)| table.as_str())
}

/// The draft's kind of join: the one it holds, or arc's default.
fn kind_of(draft: &Draft) -> &str {
    draft
        .value("kind")
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
        .unwrap_or(KINDS[0])
}

/// Whether a join of `kind` keeps the table's columns alone, and so takes no
/// prefix.
fn keeps_table_alone(kind: &str) -> bool {
    matches!(kind, "semi" | "anti")
}

/// The join as a line of SQL reads it: `left join by_age using (house_age)`,
/// `inner join customers on <condition>` or `cross join by_age`. `other` is
/// the other table as SQL spells it.
fn as_sql(draft: &Draft, other: &str) -> String {
    let kind = kind_of(draft);
    let given = |key: &str| draft.value(key).map(str::trim).filter(|v| !v.is_empty());
    let on = match (given("using"), given("condition")) {
        _ if kind == "cross" => String::new(),
        (Some(using), _) => {
            let keys: Vec<&str> = using.split(',').map(str::trim).collect();
            format!(" using ({})", keys.join(", "))
        }
        (None, Some(condition)) => format!(" on {condition}"),
        (None, None) => String::new(),
    };
    format!("{kind} join {other}{on}")
}

/// How many columns the answer adds to the table's: `None` before an answer,
/// and for a kept join being corrected, whose grid in front is the join's own
/// rows rather than the table joined.
fn added(cx: &FormCx<'_>) -> Option<usize> {
    if cx.begin.taken.is_empty() {
        return None;
    }
    let answer = cx.answer?;
    Some(
        answer
            .page
            .columns
            .len()
            .saturating_sub(cx.begin.columns.len()),
    )
}

/// A small heading over a part of the form.
fn caption(ui: &mut egui::Ui, cx: &FormCx<'_>, text: &str) {
    let sem = semantic(cx.mode.is_dark());
    ui.label(
        egui::RichText::new(text)
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// The value `key` in a field of the id named, with `hint` shown while it is
/// empty; the text when it was edited.
fn field(ui: &mut egui::Ui, draft: &Draft, key: &str, id: &str, hint: &str) -> Option<String> {
    let mut text = draft.value(key).unwrap_or_default().to_string();
    ui.add(
        egui::TextEdit::singleline(&mut text)
            .id(egui::Id::new(id))
            .font(ui_font())
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    )
    .changed()
    .then_some(text)
}

/// The form: the kind, the keys, the prefix, and the join read as SQL.
fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let mut changed = false;
    let other = other_of(draft).to_string();

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "JOIN");
    let now = kind_of(draft).to_string();
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for kind in KINDS {
            let words = egui::RichText::new(kind).font(font.clone());
            if chrome::selectable_row(ui, now == kind, words).clicked() && now != kind {
                chosen = Some(kind);
            }
        }
    });
    if let Some(kind) = chosen {
        draft.set("kind", kind.to_string());
        // arc refuses a prefix on a join that keeps the table's columns alone.
        if keeps_table_alone(kind) {
            draft.set("prefix", String::new());
        }
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "ON THE COLUMNS BOTH HOLD");
    if let Some(text) = field(ui, draft, "using", USING_FIELD, "house_age, \u{2026}") {
        draft.set("using", text);
        draft.set("condition", String::new());
        changed = true;
    }
    ui.add_space(spacing::SPACE_2);
    caption(ui, cx, "OR WHERE");
    let table = draft.on.clone().unwrap_or_default();
    let hint = format!("{table}.a = {other}.b");
    if let Some(text) = field(ui, draft, "condition", CONDITION_FIELD, &hint) {
        draft.set("condition", text);
        draft.set("using", String::new());
        changed = true;
    }

    if !keeps_table_alone(kind_of(draft)) {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ITS COLUMNS START WITH");
        let hint = format!("{other}_");
        if let Some(text) = field(ui, draft, "prefix", PREFIX_FIELD, &hint) {
            draft.set("prefix", text);
            changed = true;
        }
    }

    ui.add_space(spacing::SPACE_4);
    let spelled = (cx.begin.quote)(&other);
    ui.label(
        egui::RichText::new(as_sql(draft, &spelled))
            .font(font.clone())
            .color(chrome::colour(sem.text.secondary)),
    );
    if let Some(count) = added(cx) {
        let words = match count {
            1 => "Adds 1 column".to_string(),
            n => format!("Adds {n} columns"),
        };
        ui.label(
            egui::RichText::new(words)
                .font(font)
                .color(chrome::colour(sem.text.muted)),
        );
    }

    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "join-tables",
    verb: "join-tables",
    stage: Stage::Model,
    icon: "arrows-join",
    starts: &[
        Start::Spine { role: "other" },
        Start::Cell,
        Start::Header(HeaderPart::Menu),
    ],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "joined",
        from: By::Read("other"),
        with_by: false,
    },
};

/// `join-tables`' slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperationDescription;

    fn description() -> OperationDescription {
        OperationDescription {
            long_name: "join-tables".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        }
    }

    /// A model of two tables, `orders` and `customers`, with one relationship
    /// from `from` to `to` on the columns given, each side's in order.
    fn model(from: &str, to: &str, from_columns: &[&str], to_columns: &[&str]) -> Model {
        let list = |columns: &[&str]| {
            columns
                .iter()
                .map(|c| format!("  - {c}\n"))
                .collect::<String>()
        };
        let dataset = |name: &str| {
            format!(
                "- name: {name}\n  source: {name}.csv\n  primary_key:\n  - id\n  fields:\n  - name: \
                 id\n    expression:\n      sql: id\n    custom_extensions:\n    - vendor_name: \
                 MERIDIAN\n      data: '{{\"decided_by\":\"dovetail\"}}'\n  custom_extensions:\n  - \
                 vendor_name: MERIDIAN\n    data: '{{\"role\":\"entity\",\"role_evidence\":[],\
                 \"excluded\":false,\"decided_by\":\"dovetail\",\"source_file\":\"{name}.csv\",\
                 \"rows\":5}}'\n"
            )
        };
        let text = format!(
            "version: 0.2.0.dev0\nname: shop\ndatasets:\n{}{}relationships:\n- name: r\n  from: \
             {from}\n  to: {to}\n  from_columns:\n{}  to_columns:\n{}  custom_extensions:\n  - \
             vendor_name: MERIDIAN\n    data: \
             '{{\"grade\":\"likely\",\"evidence\":{{\"value_overlap\":1.0,\"orphans\":0,\
             \"child_rows\":8,\"child_type\":\"BIGINT\",\"parent_type\":\"BIGINT\",\
             \"types_agree\":true,\"name_similarity\":1.0}},\"cardinality\":\"N:1\",\
             \"verified\":\"full\",\"decided_by\":\"analyst\"}}'\n",
            dataset("orders"),
            dataset("customers"),
            list(from_columns),
            list(to_columns),
        );
        brightfield_ossie::read(&text).unwrap_or_else(|e| panic!("the model reads: {e:?}"))
    }

    /// The draft `begin` makes over `orders`, with `customers` taken holding
    /// the columns `theirs`, `model` given and the operation started on `column`.
    fn begun(model: Option<&Model>, column: Option<&str>, theirs: &[&str]) -> Draft {
        let columns: Vec<String> = ["order_id", "customer_id", "region", "total name"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let taken = vec![(
            "customers".to_string(),
            theirs.iter().map(|c| (*c).to_string()).collect(),
        )];
        let description = description();
        let quote = |name: &str| {
            if name.contains(' ') {
                format!("\"{name}\"")
            } else {
                name.to_string()
            }
        };
        begin(&Begin {
            start: Start::Spine { role: "other" },
            table: Some("orders"),
            column,
            columns: &columns,
            facts: &[],
            description: &description,
            taken: &taken,
            model,
            transforms: super::super::transforms(),
            quote: &quote,
        })
        .expect("the join begins")
    }

    #[test]
    fn join_keys_come_from_the_models_relationship() {
        let related = model("orders", "customers", &["customer_id"], &["id"]);
        let draft = begun(Some(&related), Some("region"), &["id", "region"]);
        assert_eq!(draft.on.as_deref(), Some("orders"));
        assert_eq!(
            draft.reads,
            [("other".to_string(), "customers".to_string())]
        );
        assert_eq!(
            draft.value("condition"),
            Some("orders.customer_id = customers.id")
        );
        assert_eq!(draft.value("using"), None);
        assert_eq!(draft.value("kind"), None);

        // Read the other way round, the columns still pair the table's first.
        let reversed = model("customers", "orders", &["id"], &["customer_id"]);
        let draft = begun(Some(&reversed), None, &["id"]);
        assert_eq!(
            draft.value("condition"),
            Some("orders.customer_id = customers.id")
        );

        // Several columns join by AND, each spelled as SQL spells it.
        let two = model(
            "orders",
            "customers",
            &["customer_id", "total name"],
            &["id", "total name 2"],
        );
        let draft = begun(Some(&two), None, &["id"]);
        assert_eq!(
            draft.value("condition"),
            Some(
                "orders.customer_id = customers.id AND orders.\"total name\" = \
                 customers.\"total name 2\""
            )
        );
    }

    #[test]
    fn a_relationship_on_the_same_names_joins_using_them() {
        let same = model("orders", "customers", &["region"], &["REGION"]);
        let draft = begun(Some(&same), None, &["REGION"]);
        assert_eq!(draft.value("using"), Some("region"));
        assert_eq!(draft.value("condition"), None);
    }

    #[test]
    fn without_a_relationship_begin_leaves_keys_for_overlap_ranking() {
        // The model relates neither table here: `begin` does not blindly fall
        // back to a same-name column before sampled overlap is measured.
        let unrelated = model("customers", "elsewhere", &["id"], &["id"]);
        let draft = begun(Some(&unrelated), Some("region"), &["customer_id", "region"]);
        assert_eq!(draft.value("using"), None);
        assert_eq!(draft.value("condition"), None);
        let draft = begun(None, Some("order_id"), &["id"]);
        assert_eq!(draft.value("using"), None);
        assert_eq!(draft.value("condition"), None);
    }

    fn meta(name: &str, finetype: Option<&str>, is_primary_key: bool) -> JoinColumnMeta {
        JoinColumnMeta {
            name: name.to_string(),
            finetype: finetype.map(str::to_string),
            is_primary_key,
        }
    }

    fn col_stat(
        name: &str,
        family: brightfield_engine::JoinStorageFamily,
        non_null_rows: u64,
        distinct_count: u64,
    ) -> JoinColumnStats {
        JoinColumnStats {
            name: name.to_string(),
            storage_type: format!("{family:?}"),
            family,
            non_null_rows,
            distinct_count,
        }
    }

    fn pair_overlap(
        left: &str,
        right: &str,
        ls: u64,
        lir: u64,
        rs: u64,
        ril: u64,
    ) -> brightfield_engine::JoinPairOverlap {
        brightfield_engine::JoinPairOverlap {
            left_column: left.to_string(),
            right_column: right.to_string(),
            left_sampled: ls,
            left_in_right: lir,
            right_sampled: rs,
            right_in_left: ril,
        }
    }

    fn spelled_plain(names: &[&str]) -> BTreeMap<String, String> {
        names
            .iter()
            .map(|n| {
                let q = if n.contains(' ') {
                    format!("\"{n}\"")
                } else {
                    (*n).to_string()
                };
                ((*n).to_string(), q)
            })
            .collect()
    }

    #[test]
    fn rank_join_keys_picks_country_overlap_over_near_zero_same_name_trap() {
        use brightfield_engine::JoinStorageFamily::{Integer, Text};
        let seed = JoinKeySeed {
            left_table: "world_cities".into(),
            right_table: "countries".into(),
            cursor_column: Some("name".into()),
            left_columns: vec![
                meta("name", Some("geography.location.city"), false),
                meta("country", Some("geography.location.country"), false),
                meta("population", None, false),
            ],
            right_columns: vec![
                meta("name", Some("geography.location.country"), true),
                meta("iso2", Some("geography.location.country_code"), false),
                meta("code", None, false),
            ],
            spelled: spelled_plain(&[
                "world_cities",
                "countries",
                "name",
                "country",
                "population",
                "iso2",
                "code",
            ]),
        };
        let sampled = JoinSampleStats {
            left_columns: vec![
                col_stat("name", Text, 33_237, 25_000),
                col_stat("country", Text, 33_237, 244),
                col_stat("population", Integer, 33_237, 20_000),
            ],
            right_columns: vec![
                col_stat("name", Text, 249, 249),
                col_stat("iso2", Text, 249, 249),
                col_stat("code", Integer, 249, 249),
            ],
            pairs: vec![
                pair_overlap("name", "name", 500, 1, 249, 3),
                pair_overlap("country", "name", 244, 236, 249, 236),
                pair_overlap("country", "iso2", 244, 0, 249, 0),
                pair_overlap("population", "code", 500, 0, 249, 0),
            ],
        };
        assert_eq!(
            rank_join_keys(&seed, &sampled),
            Some(Keys::Condition(
                "world_cities.country = countries.name".to_string()
            ))
        );
    }

    #[test]
    fn rank_join_keys_falls_back_to_none_when_only_same_name_has_near_zero_overlap() {
        use brightfield_engine::JoinStorageFamily::Text;
        let seed = JoinKeySeed {
            left_table: "cities".into(),
            right_table: "countries".into(),
            cursor_column: Some("name".into()),
            left_columns: vec![meta("name", Some("geography.location.city"), false)],
            right_columns: vec![meta("name", Some("geography.location.country"), true)],
            spelled: spelled_plain(&["cities", "countries", "name"]),
        };
        // Even with 1 coincidental overlap (e.g. Singapore) in a 10-row table,
        // `rank_join_keys` refuses the near-zero-overlap same-name trap.
        let sampled = JoinSampleStats {
            left_columns: vec![col_stat("name", Text, 10, 10)],
            right_columns: vec![col_stat("name", Text, 10, 10)],
            pairs: vec![pair_overlap("name", "name", 10, 1, 10, 1)],
        };
        assert_eq!(rank_join_keys(&seed, &sampled), None);
    }

    #[test]
    fn rank_join_keys_prefers_unique_parent_over_many_to_many_same_name_column() {
        use brightfield_engine::JoinStorageFamily::Text;
        let seed = JoinKeySeed {
            left_table: "cities".into(),
            right_table: "countries".into(),
            cursor_column: Some("region".into()),
            left_columns: vec![
                meta("country", Some("geography.location.country"), false),
                meta("region", Some("geography.location.region"), false),
            ],
            right_columns: vec![
                meta("name", Some("geography.location.country"), false),
                meta("region", Some("geography.location.region"), false),
            ],
            spelled: spelled_plain(&["cities", "countries", "country", "name", "region"]),
        };
        let sampled = JoinSampleStats {
            left_columns: vec![
                col_stat("country", Text, 1_000, 120),
                col_stat("region", Text, 1_000, 5),
            ],
            right_columns: vec![
                col_stat("name", Text, 200, 200),
                col_stat("region", Text, 200, 5),
            ],
            pairs: vec![
                pair_overlap("region", "region", 5, 5, 5, 5),
                pair_overlap("country", "name", 120, 115, 200, 115),
            ],
        };
        assert_eq!(
            rank_join_keys(&seed, &sampled),
            Some(Keys::Condition(
                "cities.country = countries.name".to_string()
            ))
        );
    }

    #[test]
    fn rank_join_keys_prefers_foreign_key_over_coincidental_sequential_id() {
        use brightfield_engine::JoinStorageFamily::Integer;
        let seed = JoinKeySeed {
            left_table: "orders".into(),
            right_table: "customers".into(),
            cursor_column: None,
            left_columns: vec![meta("id", None, false), meta("customer_id", None, false)],
            right_columns: vec![meta("id", None, true)],
            spelled: spelled_plain(&["orders", "customers", "id", "customer_id"]),
        };
        let sampled = JoinSampleStats {
            left_columns: vec![
                col_stat("id", Integer, 100, 100),
                col_stat("customer_id", Integer, 100, 20),
            ],
            right_columns: vec![col_stat("id", Integer, 20, 20)],
            pairs: vec![
                pair_overlap("id", "id", 100, 20, 20, 20),
                pair_overlap("customer_id", "id", 20, 20, 20, 20),
            ],
        };
        assert_eq!(
            rank_join_keys(&seed, &sampled),
            Some(Keys::Condition(
                "orders.customer_id = customers.id".to_string()
            ))
        );
    }

    #[test]
    fn rank_join_keys_uses_using_for_same_name_and_rejects_constant_column_noise() {
        use brightfield_engine::JoinStorageFamily::Text;
        let seed = JoinKeySeed {
            left_table: "orders".into(),
            right_table: "countries".into(),
            cursor_column: Some("country_code".into()),
            left_columns: vec![
                meta("status", None, false),
                meta(
                    "country_code",
                    Some("geography.location.country_code"),
                    false,
                ),
            ],
            right_columns: vec![
                meta("status", None, false),
                meta(
                    "COUNTRY_CODE",
                    Some("geography.location.country_code"),
                    true,
                ),
            ],
            spelled: spelled_plain(&[
                "orders",
                "countries",
                "status",
                "country_code",
                "COUNTRY_CODE",
            ]),
        };
        // Constant multi-row `status` ("active") matching 1 value in a 10-value
        // column is rejected on its own.
        let constant_only = JoinSampleStats {
            left_columns: vec![col_stat("status", Text, 100, 1)],
            right_columns: vec![col_stat("status", Text, 10, 10)],
            pairs: vec![pair_overlap("status", "status", 1, 1, 10, 1)],
        };
        assert_eq!(rank_join_keys(&seed, &constant_only), None);

        // Matching same-name column (case-insensitive) emits `Using`.
        let with_code = JoinSampleStats {
            left_columns: vec![
                col_stat("status", Text, 100, 1),
                col_stat("country_code", Text, 100, 15),
            ],
            right_columns: vec![
                col_stat("status", Text, 10, 10),
                col_stat("COUNTRY_CODE", Text, 20, 20),
            ],
            pairs: vec![
                pair_overlap("status", "status", 1, 1, 10, 1),
                pair_overlap("country_code", "COUNTRY_CODE", 15, 15, 20, 15),
            ],
        };
        assert_eq!(
            rank_join_keys(&seed, &with_code),
            Some(Keys::Using(vec!["country_code".to_string()]))
        );
    }

    #[test]
    fn rank_join_keys_rejects_uncorroborated_range_containment_in_numeric_and_date_columns() {
        use brightfield_engine::JoinStorageFamily::{Date, Integer, Numeric};
        // Low-cardinality integer measure `units` (1..12) contained inside a
        // unique `products.id` (1..200) with no matching name or semantic type.
        let int_seed = JoinKeySeed {
            left_table: "sales".into(),
            right_table: "products".into(),
            cursor_column: None,
            left_columns: vec![meta("units", None, false)],
            right_columns: vec![meta("id", None, true)],
            spelled: spelled_plain(&["sales", "products", "units", "id"]),
        };
        let int_sampled = JoinSampleStats {
            left_columns: vec![col_stat("units", Integer, 1_000, 12)],
            right_columns: vec![col_stat("id", Integer, 200, 200)],
            pairs: vec![pair_overlap("units", "id", 12, 12, 200, 12)],
        };
        assert_eq!(rank_join_keys(&int_seed, &int_sampled), None);

        // Narrow `order_date` contained inside wider `signup_date` with no
        // matching name or semantic agreement.
        let date_seed = JoinKeySeed {
            left_table: "orders".into(),
            right_table: "users".into(),
            cursor_column: None,
            left_columns: vec![meta("order_date", None, false)],
            right_columns: vec![meta("signup_date", None, false)],
            spelled: spelled_plain(&["orders", "users", "order_date", "signup_date"]),
        };
        let date_sampled = JoinSampleStats {
            left_columns: vec![col_stat("order_date", Date, 200, 10)],
            right_columns: vec![col_stat("signup_date", Date, 365, 365)],
            pairs: vec![pair_overlap("order_date", "signup_date", 10, 10, 365, 10)],
        };
        assert_eq!(rank_join_keys(&date_seed, &date_sampled), None);

        // Uncorroborated floating-point measures sharing values are rejected.
        let float_seed = JoinKeySeed {
            left_table: "sales".into(),
            right_table: "products".into(),
            cursor_column: None,
            left_columns: vec![meta("discount", None, false)],
            right_columns: vec![meta("weight", None, false)],
            spelled: spelled_plain(&["sales", "products", "discount", "weight"]),
        };
        let float_sampled = JoinSampleStats {
            left_columns: vec![col_stat("discount", Numeric, 100, 5)],
            right_columns: vec![col_stat("weight", Numeric, 5, 5)],
            pairs: vec![pair_overlap("discount", "weight", 5, 5, 5, 5)],
        };
        assert_eq!(rank_join_keys(&float_seed, &float_sampled), None);

        // Wider non-key integer measure (`age` 18..90, 73 distinct) packed
        // inside a dense unique `products.id` (1..1000) is also rejected.
        let age_seed = JoinKeySeed {
            left_table: "people".into(),
            right_table: "products".into(),
            cursor_column: None,
            left_columns: vec![meta("age", None, false)],
            right_columns: vec![meta("id", None, true)],
            spelled: spelled_plain(&["people", "products", "age", "id"]),
        };
        let age_sampled = JoinSampleStats {
            left_columns: vec![col_stat("age", Integer, 5_000, 73)],
            right_columns: vec![col_stat("id", Integer, 1_000, 1_000)],
            pairs: vec![pair_overlap("age", "id", 73, 73, 500, 36)],
        };
        assert_eq!(rank_join_keys(&age_seed, &age_sampled), None);

        // Low-cardinality `status_code` (8 HTTP codes 200..503) inside a dense
        // unique `users.id` (1..10000) must not bypass the bidirectional floor.
        let status_seed = JoinKeySeed {
            left_table: "requests".into(),
            right_table: "users".into(),
            cursor_column: None,
            left_columns: vec![meta("status_code", None, false)],
            right_columns: vec![meta("id", None, true)],
            spelled: spelled_plain(&["requests", "users", "status_code", "id"]),
        };
        let status_sampled = JoinSampleStats {
            left_columns: vec![col_stat("status_code", Integer, 5_000, 8)],
            right_columns: vec![col_stat("id", Integer, 10_000, 10_000)],
            pairs: vec![pair_overlap("status_code", "id", 8, 8, 500, 0)],
        };
        assert_eq!(rank_join_keys(&status_seed, &status_sampled), None);

        // Two independent unique sequential primary keys (`orders.id` 1..1000
        // and `products.product_id` 1..200) must not be treated as a child-to-
        // parent foreign key.
        let two_pk_seed = JoinKeySeed {
            left_table: "orders".into(),
            right_table: "products".into(),
            cursor_column: None,
            left_columns: vec![meta("id", None, true)],
            right_columns: vec![meta("product_id", None, true)],
            spelled: spelled_plain(&["orders", "products", "id", "product_id"]),
        };
        let two_pk_sampled = JoinSampleStats {
            left_columns: vec![col_stat("id", Integer, 1_000, 1_000)],
            right_columns: vec![col_stat("product_id", Integer, 200, 200)],
            pairs: vec![pair_overlap("id", "product_id", 500, 100, 200, 200)],
        };
        assert_eq!(rank_join_keys(&two_pk_seed, &two_pk_sampled), None);
    }

    #[test]
    fn rank_join_keys_rejects_uncorroborated_low_cardinality_flags_and_ratings() {
        use brightfield_engine::JoinStorageFamily::{Integer, Text};
        // Two unrelated text flag columns sharing `Y`/`N` with low uniqueness
        // on both sides must not be proposed as a join key.
        let flag_seed = JoinKeySeed {
            left_table: "orders".into(),
            right_table: "customers".into(),
            cursor_column: None,
            left_columns: vec![meta("is_gift", None, false)],
            right_columns: vec![meta("vip", None, false)],
            spelled: spelled_plain(&["orders", "customers", "is_gift", "vip"]),
        };
        let flag_sampled = JoinSampleStats {
            left_columns: vec![col_stat("is_gift", Text, 1_000, 2)],
            right_columns: vec![col_stat("vip", Text, 500, 2)],
            pairs: vec![pair_overlap("is_gift", "vip", 2, 2, 2, 2)],
        };
        assert_eq!(rank_join_keys(&flag_seed, &flag_sampled), None);

        // Two unrelated 1..5 rating columns with low uniqueness on both sides
        // must not be proposed as a join key.
        let rating_seed = JoinKeySeed {
            left_table: "reviews".into(),
            right_table: "products".into(),
            cursor_column: None,
            left_columns: vec![meta("rating", None, false)],
            right_columns: vec![meta("stars", None, false)],
            spelled: spelled_plain(&["reviews", "products", "rating", "stars"]),
        };
        let rating_sampled = JoinSampleStats {
            left_columns: vec![col_stat("rating", Integer, 1_000, 5)],
            right_columns: vec![col_stat("stars", Integer, 200, 5)],
            pairs: vec![pair_overlap("rating", "stars", 5, 5, 5, 5)],
        };
        assert_eq!(rank_join_keys(&rating_seed, &rating_sampled), None);
    }

    #[test]
    fn rank_join_keys_keeps_partial_parent_coverage_foreign_keys_over_generic_id_overlap() {
        use brightfield_engine::JoinStorageFamily::Integer;
        // `orders` (id 1..5000, customer_id 1..100) joined to `customers` (id 1..2000):
        // only 5% of customers appear in orders, yet `customer_id = id` must
        // beat `USING (id)` in both directions.
        let seed = JoinKeySeed {
            left_table: "orders".into(),
            right_table: "customers".into(),
            cursor_column: Some("id".into()),
            left_columns: vec![meta("id", None, true), meta("customer_id", None, false)],
            right_columns: vec![meta("id", None, true)],
            spelled: spelled_plain(&["orders", "customers", "id", "customer_id"]),
        };
        let sampled = JoinSampleStats {
            left_columns: vec![
                col_stat("id", Integer, 5_000, 5_000),
                col_stat("customer_id", Integer, 5_000, 100),
            ],
            right_columns: vec![col_stat("id", Integer, 2_000, 2_000)],
            pairs: vec![
                pair_overlap("id", "id", 500, 200, 500, 500),
                pair_overlap("customer_id", "id", 100, 100, 500, 25),
            ],
        };
        assert_eq!(
            rank_join_keys(&seed, &sampled),
            Some(Keys::Condition(
                "orders.customer_id = customers.id".to_string()
            ))
        );

        // Reversed direction (`customers` LEFT JOIN `orders`): still prefers
        // the true foreign-key pair over bare `id = id`.
        let rev_seed = JoinKeySeed {
            left_table: "customers".into(),
            right_table: "orders".into(),
            cursor_column: None,
            left_columns: vec![meta("id", None, true)],
            right_columns: vec![meta("id", None, true), meta("customer_id", None, false)],
            spelled: spelled_plain(&["customers", "orders", "id", "customer_id"]),
        };
        let rev_sampled = JoinSampleStats {
            left_columns: vec![col_stat("id", Integer, 2_000, 2_000)],
            right_columns: vec![
                col_stat("id", Integer, 5_000, 5_000),
                col_stat("customer_id", Integer, 5_000, 100),
            ],
            pairs: vec![
                pair_overlap("id", "id", 500, 500, 500, 200),
                pair_overlap("id", "customer_id", 500, 25, 100, 100),
            ],
        };
        assert_eq!(
            rank_join_keys(&rev_seed, &rev_sampled),
            Some(Keys::Condition(
                "customers.id = orders.customer_id".to_string()
            ))
        );

        // Partial parent coverage with a non-table-stem `_id` column (`buyer_id`
        // referencing 40 of 2000 `accounts.id`) is still pre-selected.
        let alias_seed = JoinKeySeed {
            left_table: "orders".into(),
            right_table: "accounts".into(),
            cursor_column: None,
            left_columns: vec![meta("buyer_id", None, false)],
            right_columns: vec![meta("id", None, true)],
            spelled: spelled_plain(&["orders", "accounts", "buyer_id", "id"]),
        };
        let alias_sampled = JoinSampleStats {
            left_columns: vec![col_stat("buyer_id", Integer, 1_000, 40)],
            right_columns: vec![col_stat("id", Integer, 2_000, 2_000)],
            pairs: vec![pair_overlap("buyer_id", "id", 40, 40, 500, 10)],
        };
        assert_eq!(
            rank_join_keys(&alias_seed, &alias_sampled),
            Some(Keys::Condition("orders.buyer_id = accounts.id".to_string()))
        );

        // Reversed direction (`accounts` LEFT JOIN `orders` where `orders` also
        // has a sequential `id` 1..1000 and `buyer_id` 1..40): `buyer_id` beats
        // generic `USING (id)` symmetrically.
        let rev_alias_seed = JoinKeySeed {
            left_table: "accounts".into(),
            right_table: "orders".into(),
            cursor_column: None,
            left_columns: vec![meta("id", None, true)],
            right_columns: vec![meta("id", None, true), meta("buyer_id", None, false)],
            spelled: spelled_plain(&["accounts", "orders", "id", "buyer_id"]),
        };
        let rev_alias_sampled = JoinSampleStats {
            left_columns: vec![col_stat("id", Integer, 2_000, 2_000)],
            right_columns: vec![
                col_stat("id", Integer, 1_000, 1_000),
                col_stat("buyer_id", Integer, 1_000, 40),
            ],
            pairs: vec![
                pair_overlap("id", "id", 500, 250, 500, 500),
                pair_overlap("id", "buyer_id", 500, 10, 40, 40),
            ],
        };
        assert_eq!(
            rank_join_keys(&rev_alias_seed, &rev_alias_sampled),
            Some(Keys::Condition("accounts.id = orders.buyer_id".to_string()))
        );
    }

    #[test]
    fn the_join_reads_as_a_line_of_sql() {
        let mut draft = Draft::empty("join-tables");
        draft.set("using", "house_age, rooms".to_string());
        assert_eq!(
            as_sql(&draft, "by_age"),
            "left join by_age using (house_age, rooms)"
        );
        draft.set("kind", "inner".to_string());
        draft.set("using", String::new());
        draft.set("condition", "a.x = by_age.y".to_string());
        assert_eq!(
            as_sql(&draft, "by_age"),
            "inner join by_age on a.x = by_age.y"
        );
        draft.set("kind", "cross".to_string());
        assert_eq!(as_sql(&draft, "by_age"), "cross join by_age");
    }
}

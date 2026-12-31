//! The silver tables: an analyst's raw tables cast through FineType's transformation contracts.
//!
//! Each column the model labels is cast by the SQL its label carries, wrapped in `TRY(...)` so a
//! value that does not cast becomes NULL and the table still builds. The raw value of every such
//! failure is kept in a `<dataset>__failed` companion table, so nothing is lost by the cast. A
//! dataset folded into another is joined onto it as one `STRUCT` column named by its `fold_column`
//! (or its dataset name when `fold_column` is absent), with its join keys left out.
//!
//! The contracts are FineType's, vendored at the tag the rest of the app stages FineType from (see
//! `vendor/finetype/README.md`), so the cast and the classifier that chose the labels agree.

use std::collections::{BTreeMap, HashSet};

use brightfield_ossie::{Dataset, Model, Relationship, LINEAGE};
use serde::Deserialize;

/// The text of the vendored file, which `scripts/vendor-finetype-transforms.sh` writes.
const VENDORED: &str = include_str!("../vendor/finetype/transforms.json");

/// What FineType's definition of one label says about casting it.
#[derive(Debug, Clone, Deserialize)]
struct Contract {
    duckdb_type: String,
    transform: Option<String>,
}

/// FineType's transformation contract for each label: the DuckDB type and the SQL that casts a
/// value to it, with `{col}` standing for the column.
#[derive(Debug, Clone, Deserialize)]
pub struct FinetypeTransforms {
    tag: String,
    labels: BTreeMap<String, Contract>,
}

impl FinetypeTransforms {
    /// The contracts vendored into this crate.
    ///
    /// # Panics
    ///
    /// If the vendored file does not parse, which `vendored_file_reads` in the tests rules out.
    #[must_use]
    pub fn vendored() -> Self {
        Self::from_json(VENDORED).expect("the vendored transforms parse")
    }

    /// Read contracts from the JSON `scripts/vendor-finetype-transforms.sh` writes.
    ///
    /// # Errors
    ///
    /// The parse error, when `json` is not that shape.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// The FineType tag the contracts were taken from.
    #[must_use]
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// The DuckDB type `label` casts to, or `None` for a label FineType does not define.
    #[must_use]
    pub fn duckdb_type(&self, label: &str) -> Option<&str> {
        self.labels.get(label).map(|c| c.duckdb_type.as_str())
    }

    /// The SQL that casts a value of `label`, or `None` for a label with no transform or an
    /// unknown one.
    #[must_use]
    pub fn transform(&self, label: &str) -> Option<&str> {
        self.labels.get(label)?.transform.as_deref()
    }

    /// Every label the contracts define, in name order: the types a column can be given.
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.labels.keys().map(String::as_str)
    }
}

/// `name` as a SQL identifier.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `s` as a SQL string literal.
fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The SQL that casts `column` for `finetype`, without the name it is selected as; `None` when
/// the column passes through.
///
/// This is FineType's own five-branch projection with the cast wrapped in `TRY`: no label, a
/// label the contracts do not define, or a VARCHAR label passes the column through; a label with a
/// transform takes it with `{col}` replaced; any other is a `TRY_CAST` to its type. A transform
/// that is `{col}` alone passes the column through too: it marks a column DuckDB already holds in
/// the label's type (a list, a struct, a geometry), which reading as text would lose.
#[must_use]
pub fn cast_expr(
    column: &str,
    finetype: Option<&str>,
    transforms: &FinetypeTransforms,
) -> Option<String> {
    cast_of(&quoted(column), finetype, transforms)
}

/// [`cast_expr`] over `column` read as text ([`as_text`]), the way a silver table's source reads
/// a column it casts, for a select that reads the column as DuckDB typed it.
#[must_use]
pub fn cast_expr_over_text(
    column: &str,
    finetype: Option<&str>,
    transforms: &FinetypeTransforms,
) -> Option<String> {
    cast_of(&as_text(column), finetype, transforms)
}

/// `column` read as text, so a column DuckDB typed on load (a date, say) meets a transform
/// written for text.
#[must_use]
pub fn as_text(column: &str) -> String {
    let col = quoted(column);
    format!("CAST({col} AS VARCHAR)")
}

/// The projection [`cast_expr`] describes, with `col` as the SQL the transform reads.
fn cast_of(col: &str, finetype: Option<&str>, transforms: &FinetypeTransforms) -> Option<String> {
    let label = finetype?;
    let ty = transforms.duckdb_type(label)?;
    let transform = transforms.transform(label);
    if ty == "VARCHAR" || transform.is_some_and(|t| t.trim() == "{col}") {
        return None;
    }
    Some(match transform {
        Some(transform) => format!("TRY({})", transform.replace("{col}", col)),
        None => format!("TRY_CAST({col} AS {ty})"),
    })
}

/// The projection of `column` into a silver table: the cast named as the column, or the column
/// itself when it passes through.
#[must_use]
pub fn cast_projection(
    column: &str,
    finetype: Option<&str>,
    transforms: &FinetypeTransforms,
) -> String {
    match cast_expr(column, finetype, transforms) {
        Some(expr) => format!("{expr} AS {}", quoted(column)),
        None => quoted(column),
    }
}

/// A dataset gets silver tables unless it is excluded, folded into another, or one part of a
/// combined dataset, whose silver table reads the parts' raw tables through its own query.
#[must_use]
pub fn has_silver(d: &Dataset) -> bool {
    d.has_own_table()
}

/// The raw table of `dataset` with the columns that will be cast read as text, so a column DuckDB
/// typed on load (a date, say) meets a transform written for text.
fn source(d: &Dataset, transforms: &FinetypeTransforms) -> String {
    let mut columns: Vec<String> = LINEAGE.iter().map(|c| quoted(c)).collect();
    for f in &d.fields {
        let col = quoted(&f.name);
        if cast_expr(&f.name, f.meta.finetype.as_deref(), transforms).is_some() {
            columns.push(format!("{} AS {col}", as_text(&f.name)));
        } else {
            columns.push(col);
        }
    }
    if d.meta.combination.is_some() {
        // The combined query has no lineage columns of its own, so a typed row with none of
        // them goes first: `UNION ALL BY NAME` then puts them ahead of the query's columns, and
        // they read NULL where the parts' raw tables are no longer one table's rows.
        return format!(
            "SELECT {} FROM (SELECT NULL::VARCHAR AS \"__source_file\", NULL::VARCHAR AS \
             \"__source_part\", NULL::BIGINT AS \"__source_row\" WHERE false \
             UNION ALL BY NAME SELECT * FROM ({}))",
            columns.join(", "),
            d.source
        );
    }
    format!(
        "SELECT {} FROM {}",
        columns.join(", "),
        quoted(&format!("raw_{}", d.name))
    )
}

/// The `ORDER BY` that picks a folded dataset's first row for a key. A combined dataset has NULL
/// lineage, so the file and row alone leave the pick to chance: its token column, then every
/// field, break the tie the same way on each build.
fn fold_order(d: &Dataset) -> String {
    let mut order = vec![quoted("__source_file"), quoted("__source_row")];
    // The fold selects only lineage and the fields, so a token column the analyst removed or
    // renamed out of them is not there to order by.
    if let Some(token) = d
        .meta
        .combination
        .as_ref()
        .and_then(|c| c.token_column.as_ref())
        .filter(|t| d.fields.iter().any(|f| f.name == **t))
    {
        order.push(quoted(token));
    }
    if d.meta.combination.is_some() {
        order.extend(d.fields.iter().map(|f| quoted(&f.name)));
    }
    order.join(", ")
}

/// `d`'s columns as cast, lineage first, to select from [`source`].
fn projections(d: &Dataset, transforms: &FinetypeTransforms) -> Vec<String> {
    let mut out: Vec<String> = LINEAGE.iter().map(|c| quoted(c)).collect();
    out.extend(
        d.fields
            .iter()
            .map(|f| cast_projection(&f.name, f.meta.finetype.as_deref(), transforms)),
    );
    out
}

/// `d`'s raw rows cast as its silver table casts them, lineage first: the same `TRY` projection
/// over the same text-read source, without the folds a host's silver table joins on. A value that
/// does not cast reads NULL rather than failing the statement. For reading a dataset that has no
/// silver table of its own, because it is left out or folded into another.
#[must_use]
pub fn cast_rows_sql(d: &Dataset, transforms: &FinetypeTransforms) -> String {
    format!(
        "SELECT {} FROM ({})",
        projections(d, transforms).join(", "),
        source(d, transforms)
    )
}

/// The join between a host and a dataset folded into it: the host's key columns and the folded
/// dataset's, which the relationship may state in either direction.
fn fold_keys<'m>(
    model: &'m Model,
    host: &str,
    folded: &str,
) -> Option<(&'m [String], &'m [String])> {
    model.relationships.iter().find_map(|r: &Relationship| {
        if r.from == host && r.to == folded {
            Some((r.from_columns.as_slice(), r.to_columns.as_slice()))
        } else if r.from == folded && r.to == host {
            Some((r.to_columns.as_slice(), r.from_columns.as_slice()))
        } else {
            None
        }
    })
}

/// A dataset folded into a host, with the key columns that join them: the host's and its own.
struct Fold<'m> {
    dataset: &'m Dataset,
    host_keys: &'m [String],
    keys: &'m [String],
}

/// The datasets folded into `host` that can be joined: not excluded, and tied to it by a
/// relationship with the same number of key columns on each side.
fn folds_of<'m>(model: &'m Model, host: &str) -> Vec<Fold<'m>> {
    model
        .datasets
        .iter()
        .filter(|f| f.meta.folded_into.as_deref() == Some(host) && !f.meta.excluded)
        .filter_map(|dataset| {
            let (host_keys, keys) = fold_keys(model, host, &dataset.name)?;
            (!host_keys.is_empty() && host_keys.len() == keys.len()).then_some(Fold {
                dataset,
                host_keys,
                keys,
            })
        })
        .collect()
}

/// One folded dataset's column shape in its host's silver table: the struct column name and the
/// non-key fields packed inside it, in dataset field order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldColumn {
    /// The folded dataset's name in the model.
    pub dataset: String,
    /// The `STRUCT` column name emitted on the host's silver table (deduped against lineage, host
    /// fields, and earlier folds).
    pub column: String,
    /// The folded dataset's non-key field names packed into the struct. Empty when every field of
    /// the folded dataset is part of the join key, in which case no struct column is projected.
    pub fields: Vec<String>,
}

/// The `STRUCT` column name each fold takes in `host`'s silver table, in `folds` order: the folded
/// dataset's `fold_column` when present and non-empty, otherwise its dataset name. A name that
/// matches a lineage column, a host field, or an earlier fold's column (compared without regard to
/// case, as DuckDB does) takes a `_2`, `_3` suffix. Both [`silver_sql`] and [`failed_sql`] name
/// folded columns by this.
fn fold_columns_for(host: &Dataset, folds: &[Fold]) -> Vec<FoldColumn> {
    let mut taken: HashSet<String> = LINEAGE.iter().map(|c| (*c).to_string()).collect();
    taken.extend(host.fields.iter().map(|f| f.name.to_lowercase()));
    folds
        .iter()
        .map(|fold| {
            let fields: Vec<String> = fold
                .dataset
                .fields
                .iter()
                .filter(|f| !fold.keys.contains(&f.name))
                .map(|f| f.name.clone())
                .collect();
            let base = fold
                .dataset
                .meta
                .fold_column
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&fold.dataset.name);
            let mut column = base.to_string();
            if !fields.is_empty() {
                let mut suffix = 2;
                while !taken.insert(column.to_lowercase()) {
                    column = format!("{base}_{suffix}");
                    suffix += 1;
                }
            }
            FoldColumn {
                dataset: fold.dataset.name.clone(),
                column,
                fields,
            }
        })
        .collect()
}

/// The `STRUCT` columns [`silver_sql`] emits on `dataset`'s silver table for datasets folded into
/// it, in model order. Empty when `dataset` gets no silver table or has no joinable folds.
#[must_use]
pub fn fold_columns(model: &Model, dataset: &str) -> Vec<FoldColumn> {
    let Some(d) = silver_dataset(model, dataset) else {
        return Vec::new();
    };
    let folds = folds_of(model, dataset);
    fold_columns_for(d, &folds)
}

/// The dataset `dataset` names, when it gets silver tables.
fn silver_dataset<'m>(model: &'m Model, dataset: &str) -> Option<&'m Dataset> {
    model
        .datasets
        .iter()
        .find(|d| d.name == dataset)
        .filter(|d| has_silver(d))
}

/// The statement that makes `dataset`'s silver table from its raw table, or an empty string for a
/// dataset that is excluded, folded into another, or not in the model.
///
/// The table has the lineage columns, then each field's cast under its own name, then each
/// dataset folded into this one, joined on the relationship between them as one `STRUCT` column
/// named by `fold_column` (or the folded dataset's name when `fold_column` is absent) holding its
/// non-key cast fields. Unmatched `LEFT JOIN` rows yield a `NULL` struct rather than a struct of
/// nulls. A folded dataset is reduced to its first row (by source file and row) for each cast key
/// before the join, so the table has a row for each row of the raw one; a struct column name that
/// would repeat a column already there takes a `_2`, `_3` suffix.
#[must_use]
pub fn silver_sql(model: &Model, dataset: &str, transforms: &FinetypeTransforms) -> String {
    let Some(d) = silver_dataset(model, dataset) else {
        return String::new();
    };
    let mut ctes = vec![format!(
        "host AS (SELECT {} FROM ({}))",
        projections(d, transforms).join(", "),
        source(d, transforms)
    )];
    let folds = folds_of(model, dataset);
    let fold_cols = fold_columns_for(d, &folds);
    let mut select = vec!["host.*".to_string()];
    let mut joins = Vec::new();
    for (n, (fold, info)) in folds.iter().zip(&fold_cols).enumerate() {
        let alias = format!("fold_{n}");
        let partition: Vec<String> = fold.keys.iter().map(|k| quoted(k)).collect();
        ctes.push(format!(
            "{alias} AS (SELECT * FROM (SELECT {} FROM ({})) QUALIFY row_number() OVER \
             (PARTITION BY {} ORDER BY {}) = 1)",
            projections(fold.dataset, transforms).join(", "),
            source(fold.dataset, transforms),
            partition.join(", "),
            fold_order(fold.dataset)
        ));
        let on: Vec<String> = fold
            .host_keys
            .iter()
            .zip(fold.keys)
            .map(|(h, f)| format!("host.{} = {alias}.{}", quoted(h), quoted(f)))
            .collect();
        joins.push(format!("LEFT JOIN {alias} ON {}", on.join(" AND ")));
        if !info.fields.is_empty() {
            let entries: Vec<String> = info
                .fields
                .iter()
                .map(|field| {
                    let q = quoted(field);
                    format!("{q} := {alias}.{q}")
                })
                .collect();
            let first_key = quoted(&fold.keys[0]);
            select.push(format!(
                "CASE WHEN {alias}.{first_key} IS NOT NULL THEN struct_pack({}) END AS {}",
                entries.join(", "),
                quoted(&info.column)
            ));
        }
    }
    format!(
        "CREATE OR REPLACE TABLE {} AS WITH {} SELECT {} FROM host {}",
        quoted(dataset),
        ctes.join(", "),
        select.join(", "),
        joins.join(" ")
    )
}

/// One `SELECT` per typed column of `d` that lists the values of `from` that were present and did
/// not cast, each under the column name `name_of` gives its field.
fn failures(
    d: &Dataset,
    from: &str,
    name_of: &dyn Fn(&str) -> String,
    transforms: &FinetypeTransforms,
) -> Vec<String> {
    let lineage = LINEAGE
        .iter()
        .map(|c| quoted(c))
        .collect::<Vec<_>>()
        .join(", ");
    d.fields
        .iter()
        .filter_map(|f| {
            let expr = cast_expr(&f.name, f.meta.finetype.as_deref(), transforms)?;
            let col = quoted(&f.name);
            Some(format!(
                "SELECT {lineage}, {} AS \"column\", {col} AS \"value\" FROM {from} \
                 WHERE {col} IS NOT NULL AND {expr} IS NULL",
                literal(&name_of(&f.name))
            ))
        })
        .collect()
}

/// The statement that makes `<dataset>__failed`, or an empty string where [`silver_sql`] makes no
/// table. It holds one row per value that was present in a raw table and did not cast: the row's
/// lineage columns, the `column` it was in and its raw `value`. The values of the datasets folded
/// into this one are listed too, with the folded dataset's own lineage and the column named
/// `<fold_column>.<field>`.
#[must_use]
pub fn failed_sql(model: &Model, dataset: &str, transforms: &FinetypeTransforms) -> String {
    let Some(d) = silver_dataset(model, dataset) else {
        return String::new();
    };
    let target = quoted(&format!("{dataset}__failed"));
    let mut ctes = vec![format!("src AS ({})", source(d, transforms))];
    let mut parts = failures(d, "src", &|field| field.to_string(), transforms);
    let folds = folds_of(model, dataset);
    let fold_cols = fold_columns_for(d, &folds);
    for (n, (fold, info)) in folds.iter().zip(&fold_cols).enumerate() {
        let alias = format!("fold_src_{n}");
        let name_of = |field: &str| format!("{}.{field}", info.column);
        let found = failures(fold.dataset, &alias, &name_of, transforms);
        if !found.is_empty() {
            ctes.push(format!("{alias} AS ({})", source(fold.dataset, transforms)));
            parts.extend(found);
        }
    }
    if parts.is_empty() {
        return format!(
            "CREATE OR REPLACE TABLE {target} AS SELECT NULL::VARCHAR AS \"__source_file\", \
             NULL::VARCHAR AS \"__source_part\", NULL::BIGINT AS \"__source_row\", \
             NULL::VARCHAR AS \"column\", NULL::VARCHAR AS \"value\" WHERE false"
        );
    }
    format!(
        "CREATE OR REPLACE TABLE {target} AS WITH {} {}",
        ctes.join(", "),
        parts.join(" UNION ALL ")
    )
}

/// Whether `field` of `dataset` could be read as `finetype` in place of the type it has, over the
/// raw table: a query of one row with two counts. `converts` is the values that do not convert now
/// and would. `upset` is what the change would spoil: a value read now that would be read
/// otherwise or no longer read, and a value it would convert that is not written as `written_as`,
/// a regular expression, says, since a transform can make a number of text that is not one. A
/// number the change would round is spoilt too: one read exactly now that does not come back from
/// the new type, and one of more digits than a `DOUBLE` keeps.
///
/// `None` for a field the silver table does not cast, or a type with no cast.
#[must_use]
pub fn retype_fit_sql(
    model: &Model,
    dataset: &str,
    field: &str,
    (finetype, written_as): (&str, &str),
    transforms: &FinetypeTransforms,
) -> Option<String> {
    let (src, now, then) = retype_parts(model, dataset, field, finetype, transforms)?;
    let value = quoted(field);
    Some(format!(
        "SELECT count(*) FILTER (WHERE now IS NULL AND after IS NOT NULL) AS converts, \
         count(*) FILTER (WHERE (now IS NOT NULL AND (after IS NULL OR now::DOUBLE <> \
         after::DOUBLE OR TRY(cast_to_type(after, now)) IS DISTINCT FROM now)) \
         OR (now IS NULL AND after IS NOT NULL AND (NOT regexp_full_match(value, {}) \
         OR (typeof(after) = 'DOUBLE' AND \
         length(regexp_replace(value, '[^0-9]', '', 'g')) > 15)))) AS upset \
         FROM (SELECT {value} AS value, {now} AS now, {then} AS after FROM ({src})) \
         WHERE value IS NOT NULL",
        literal(written_as)
    ))
}

/// The values of `field` that do not convert now and would as `finetype`, one row each: the
/// column, the value as it is written and what it would be read as, then where it came from.
#[must_use]
pub fn retype_preview_sql(
    model: &Model,
    dataset: &str,
    field: &str,
    finetype: &str,
    transforms: &FinetypeTransforms,
) -> Option<String> {
    let (src, now, then) = retype_parts(model, dataset, field, finetype, transforms)?;
    let value = quoted(field);
    let lineage: Vec<String> = LINEAGE.iter().map(|c| quoted(c)).collect();
    Some(format!(
        "SELECT {} AS \"column\", {value} AS \"value\", {then} AS \"read as\", {} FROM ({src}) \
         WHERE {value} IS NOT NULL AND {now} IS NULL AND {then} IS NOT NULL",
        literal(field),
        lineage.join(", ")
    ))
}

/// The raw rows of `dataset` read as text, and `field`'s cast to its type now and to `finetype`.
fn retype_parts(
    model: &Model,
    dataset: &str,
    field: &str,
    finetype: &str,
    transforms: &FinetypeTransforms,
) -> Option<(String, String, String)> {
    let d = silver_dataset(model, dataset)?;
    let held = d.fields.iter().find(|f| f.name == field)?;
    let now = cast_expr(field, held.meta.finetype.as_deref(), transforms)?;
    let then = cast_expr(field, Some(finetype), transforms)?;
    Some((source(d, transforms), now, then))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendored_file_reads() {
        let t = FinetypeTransforms::vendored();
        assert!(t.labels.len() > 100);
        assert!(t.tag().starts_with('v'));
        let labels: Vec<&str> = t.labels().collect();
        assert_eq!(labels.len(), t.labels.len());
        assert!(labels.windows(2).all(|w| w[0] < w[1]), "in name order");
        assert!(labels.contains(&"representation.numeric.integer_number"));
    }
}

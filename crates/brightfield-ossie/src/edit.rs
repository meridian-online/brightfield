//! The analyst's edits to a model. Each one returns a new model and marks what it
//! touched as the analyst's, so discovery and verification leave it alone.

use std::fmt;

use crate::merge::same_join;
use crate::{
    DecidedBy, Evidence, Grade, KeyCleaning, Model, Relationship, RelationshipMeta, Role, Verified,
};

/// Payload for [`Edit::UpdateJoinMeta`], boxed so [`Edit`] stays compact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinMetaUpdate {
    pub relationship: String,
    pub join_kind: Option<String>,
    pub prefix: Option<String>,
    pub materialised_step: Option<String>,
    pub left_clean_step: Option<String>,
    pub right_clean_step: Option<String>,
    pub key_cleaning: Option<KeyCleaning>,
}

/// Payload for [`Edit::SyncJoin`], boxed so [`Edit`] stays compact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinSync {
    pub from: String,
    pub to: String,
    pub from_columns: Vec<String>,
    pub to_columns: Vec<String>,
    pub join_kind: Option<String>,
    pub prefix: Option<String>,
    pub materialised_step: Option<String>,
    pub left_clean_step: Option<String>,
    pub right_clean_step: Option<String>,
    pub key_cleaning: Option<KeyCleaning>,
}

/// One change the analyst makes to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    KeepJoin {
        relationship: String,
    },
    DropJoin {
        relationship: String,
    },
    AddJoin {
        from: String,
        from_columns: Vec<String>,
        to: String,
        to_columns: Vec<String>,
    },
    ChangeKeys {
        relationship: String,
        from_columns: Vec<String>,
        to_columns: Vec<String>,
    },
    SetRole {
        dataset: String,
        role: Role,
    },
    Fold {
        dataset: String,
        into: String,
    },
    Unfold {
        dataset: String,
    },
    /// Take a combined table apart: its parts become tables of their own and it leaves the model.
    Split {
        dataset: String,
    },
    Exclude {
        dataset: String,
    },
    Include {
        dataset: String,
    },
    Retype {
        dataset: String,
        field: String,
        finetype: String,
    },
    UpdateJoinMeta(Box<JoinMetaUpdate>),
    SyncJoin(Box<JoinSync>),
}

/// Why an edit was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditError(pub String);

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EditError {}

fn err<T>(message: String) -> Result<T, EditError> {
    Err(EditError(message))
}

fn empty_evidence() -> Evidence {
    Evidence {
        value_overlap: 0.0,
        orphans: 0,
        child_rows: 0,
        child_type: None,
        parent_type: None,
        types_agree: false,
        name_similarity: 0.0,
        parent_duplicates: 0,
        other: serde_json::Map::new(),
    }
}

/// Apply one edit to a copy of `model`.
pub fn apply(model: &Model, edit: &Edit) -> Result<Model, EditError> {
    let mut m = model.clone();
    match edit {
        Edit::KeepJoin { relationship } => {
            relationship_mut(&mut m, relationship)?.meta.decided_by = DecidedBy::Analyst;
        }
        Edit::DropJoin { relationship } => {
            let at = relationship_index(&m, relationship)?;
            let r = &m.relationships[at];
            let joins = |a: &str, b: &str| {
                m.relationships
                    .iter()
                    .filter(|x| (x.from == a && x.to == b) || (x.from == b && x.to == a))
                    .count()
            };
            for (child, host) in [(&r.from, &r.to), (&r.to, &r.from)] {
                let folded = m
                    .datasets
                    .iter()
                    .any(|d| d.name == *child && d.meta.folded_into.as_deref() == Some(host));
                if folded && joins(child, host) == 1 {
                    return err(format!(
                        "{relationship} is the only join folding {child} into {host}: unfold {child} first"
                    ));
                }
            }
            let mut dropped = m.relationships.remove(at);
            dropped.meta.decided_by = DecidedBy::Analyst;
            m.meta.rejected.push(dropped);
        }
        Edit::AddJoin {
            from,
            from_columns,
            to,
            to_columns,
        } => {
            dataset_index(&m, from)?;
            dataset_index(&m, to)?;
            if from_columns.is_empty() || from_columns.len() != to_columns.len() {
                return err(format!(
                    "a join from {from} to {to} needs the same, non-zero number of columns on each side"
                ));
            }
            if m.relationships.iter().any(|r| {
                r.from == *from
                    && r.to == *to
                    && r.from_columns == *from_columns
                    && r.to_columns == *to_columns
            }) {
                return err(format!(
                    "the model already joins {from} to {to} on those columns"
                ));
            }
            let name = unique_name(&format!("{from}_{to}"), &m.relationships, &m.meta.rejected);
            m.relationships.push(Relationship {
                name,
                from: from.clone(),
                to: to.clone(),
                from_columns: from_columns.clone(),
                to_columns: to_columns.clone(),
                meta: RelationshipMeta {
                    grade: Grade::Possible,
                    evidence: Evidence {
                        value_overlap: 0.0,
                        orphans: 0,
                        child_rows: 0,
                        child_type: None,
                        parent_type: None,
                        types_agree: false,
                        name_similarity: 0.0,
                        parent_duplicates: 0,
                        other: serde_json::Map::new(),
                    },
                    cardinality: "N:1".to_string(),
                    verified: Verified::Unmeasured,
                    decided_by: DecidedBy::Analyst,
                    warning: None,
                    materialised_step: None,
                    join_kind: None,
                    prefix: None,
                    left_clean_step: None,
                    right_clean_step: None,
                    key_cleaning: None,
                    other: serde_json::Map::new(),
                },
                extras: Default::default(),
                other_extensions: Vec::new(),
            });
        }
        Edit::ChangeKeys {
            relationship,
            from_columns,
            to_columns,
        } => {
            if from_columns.is_empty() || from_columns.len() != to_columns.len() {
                return err(format!(
                    "{relationship} needs the same, non-zero number of columns on each side"
                ));
            }
            let at = relationship_index(&m, relationship)?;
            let mut changed = m.relationships[at].clone();
            changed.from_columns = from_columns.clone();
            changed.to_columns = to_columns.clone();
            // Keep the join discovery found as a rejected one, so a rediscovery
            // doesn't add it back beside the corrected keys.
            let original = &m.relationships[at];
            if !same_join(original, &changed) {
                let mut kept = original.clone();
                kept.name = unique_name(&kept.name, &m.relationships, &m.meta.rejected);
                kept.meta.decided_by = DecidedBy::Analyst;
                m.meta.rejected.push(kept);
            }
            // Changing back to a rejected join takes it out of the rejected list.
            m.meta.rejected.retain(|x| !same_join(x, &changed));
            let r = &mut m.relationships[at];
            r.from_columns = from_columns.clone();
            r.to_columns = to_columns.clone();
            r.meta.verified = Verified::Unmeasured;
            r.meta.decided_by = DecidedBy::Analyst;
        }
        Edit::SetRole { dataset, role } => {
            let d = dataset_mut(&mut m, dataset)?;
            d.meta.role = *role;
            d.meta.decided_by = DecidedBy::Analyst;
        }
        Edit::Fold { dataset, into } => {
            dataset_index(&m, dataset)?;
            dataset_index(&m, into)?;
            let joined = m.relationships.iter().any(|r| {
                (r.from == *dataset && r.to == *into) || (r.from == *into && r.to == *dataset)
            });
            if !joined {
                return err(format!(
                    "{dataset} cannot fold into {into}: no relationship joins them"
                ));
            }
            // The join the fold rests on is the analyst's now, so discovery keeps it.
            for r in &mut m.relationships {
                if (r.from == *dataset && r.to == *into) || (r.from == *into && r.to == *dataset) {
                    r.meta.decided_by = DecidedBy::Analyst;
                }
            }
            let d = dataset_mut(&mut m, dataset)?;
            d.meta.folded_into = Some(into.clone());
            d.meta.role = Role::Reference;
            d.meta.decided_by = DecidedBy::Analyst;
        }
        Edit::Unfold { dataset } => {
            let d = dataset_mut(&mut m, dataset)?;
            d.meta.folded_into = None;
            d.meta.decided_by = DecidedBy::Analyst;
        }
        Edit::Split { dataset } => split(&mut m, dataset)?,
        Edit::Exclude { dataset } => {
            let d = dataset_mut(&mut m, dataset)?;
            d.meta.excluded = true;
            d.meta.decided_by = DecidedBy::Analyst;
        }
        Edit::Include { dataset } => {
            let d = dataset_mut(&mut m, dataset)?;
            d.meta.excluded = false;
            d.meta.decided_by = DecidedBy::Analyst;
        }
        Edit::Retype {
            dataset,
            field,
            finetype,
        } => {
            let d = dataset_mut(&mut m, dataset)?;
            let Some(f) = d.fields.iter_mut().find(|f| f.name == *field) else {
                return err(format!("{dataset} has no field {field}"));
            };
            f.meta.finetype = Some(finetype.clone());
            f.meta.decided_by = DecidedBy::Analyst;
        }
        Edit::UpdateJoinMeta(update) => {
            let JoinMetaUpdate {
                relationship,
                join_kind,
                prefix,
                materialised_step,
                left_clean_step,
                right_clean_step,
                key_cleaning,
            } = update.as_ref();
            let r = relationship_mut(&mut m, relationship)?;
            r.meta.join_kind.clone_from(join_kind);
            r.meta.prefix.clone_from(prefix);
            r.meta.materialised_step.clone_from(materialised_step);
            r.meta.left_clean_step.clone_from(left_clean_step);
            r.meta.right_clean_step.clone_from(right_clean_step);
            r.meta.key_cleaning = key_cleaning.clone().filter(|kc| !kc.is_empty());
            r.meta.decided_by = DecidedBy::Analyst;
        }
        Edit::SyncJoin(sync) => {
            let JoinSync {
                from,
                to,
                from_columns,
                to_columns,
                join_kind,
                prefix,
                materialised_step,
                left_clean_step,
                right_clean_step,
                key_cleaning,
            } = sync.as_ref();
            dataset_index(&m, from)?;
            dataset_index(&m, to)?;
            if from_columns.is_empty() || from_columns.len() != to_columns.len() {
                return err(format!(
                    "a join from {from} to {to} needs the same, non-zero number of columns on each side"
                ));
            }
            let normalised_cleaning = key_cleaning.clone().filter(|kc| !kc.is_empty());
            let cols_match = |a: &[String], b: &[String]| {
                a.len() == b.len()
                    && a.iter()
                        .zip(b.iter())
                        .all(|(x, y)| x.eq_ignore_ascii_case(y))
            };
            let existing_idx = materialised_step
                .as_deref()
                .and_then(|step| {
                    m.relationships.iter().position(|r| {
                        r.meta
                            .materialised_step
                            .as_deref()
                            .is_some_and(|s| s.eq_ignore_ascii_case(step))
                    })
                })
                .or_else(|| {
                    m.relationships.iter().position(|r| {
                        let step_compatible = r.meta.materialised_step.is_none()
                            || match (&r.meta.materialised_step, materialised_step) {
                                (Some(existing), Some(target)) => {
                                    existing.eq_ignore_ascii_case(target)
                                }
                                _ => false,
                            };
                        step_compatible
                            && r.from.eq_ignore_ascii_case(from)
                            && r.to.eq_ignore_ascii_case(to)
                            && cols_match(&r.from_columns, from_columns)
                            && cols_match(&r.to_columns, to_columns)
                    })
                });
            if let Some(idx) = existing_idx {
                let keys_changed = {
                    let r = &m.relationships[idx];
                    !r.from.eq_ignore_ascii_case(from)
                        || !r.to.eq_ignore_ascii_case(to)
                        || !cols_match(&r.from_columns, from_columns)
                        || !cols_match(&r.to_columns, to_columns)
                };
                if keys_changed {
                    let mut kept = m.relationships[idx].clone();
                    kept.name = unique_name(&kept.name, &m.relationships, &m.meta.rejected);
                    kept.meta.decided_by = DecidedBy::Analyst;
                    m.meta.rejected.push(kept);

                    let mut changed = m.relationships[idx].clone();
                    changed.from.clone_from(from);
                    changed.to.clone_from(to);
                    changed.from_columns.clone_from(from_columns);
                    changed.to_columns.clone_from(to_columns);
                    m.meta.rejected.retain(|x| !same_join(x, &changed));
                }
                let r = &mut m.relationships[idx];
                r.from.clone_from(from);
                r.to.clone_from(to);
                r.from_columns.clone_from(from_columns);
                r.to_columns.clone_from(to_columns);
                if keys_changed {
                    r.meta.verified = Verified::Unmeasured;
                    r.meta.evidence = empty_evidence();
                }
                r.meta.join_kind.clone_from(join_kind);
                r.meta.prefix.clone_from(prefix);
                r.meta.materialised_step.clone_from(materialised_step);
                r.meta.left_clean_step.clone_from(left_clean_step);
                r.meta.right_clean_step.clone_from(right_clean_step);
                r.meta.key_cleaning = normalised_cleaning;
                r.meta.decided_by = DecidedBy::Analyst;
            } else {
                m.meta.rejected.retain(|x| {
                    !(x.from.eq_ignore_ascii_case(from)
                        && x.to.eq_ignore_ascii_case(to)
                        && cols_match(&x.from_columns, from_columns)
                        && cols_match(&x.to_columns, to_columns))
                });
                let name = unique_name(&format!("{from}_{to}"), &m.relationships, &m.meta.rejected);
                m.relationships.push(Relationship {
                    name,
                    from: from.clone(),
                    to: to.clone(),
                    from_columns: from_columns.clone(),
                    to_columns: to_columns.clone(),
                    meta: RelationshipMeta {
                        grade: Grade::Possible,
                        evidence: empty_evidence(),
                        cardinality: "N:1".to_string(),
                        verified: Verified::Unmeasured,
                        decided_by: DecidedBy::Analyst,
                        warning: None,
                        materialised_step: materialised_step.clone(),
                        join_kind: join_kind.clone(),
                        prefix: prefix.clone(),
                        left_clean_step: left_clean_step.clone(),
                        right_clean_step: right_clean_step.clone(),
                        key_cleaning: normalised_cleaning,
                        other: serde_json::Map::new(),
                    },
                    extras: Default::default(),
                    other_extensions: Vec::new(),
                });
            }
        }
    }
    refuse_new_strands(model, &m)?;
    Ok(m)
}

/// Take the combined dataset `name` out of `m` and make each of its parts a table of its own,
/// decided by the analyst, so a later discovery pass does not combine them again
/// ([`crate::merge_discovery`]).
///
/// What was said of the combined table goes to the parts where it still holds:
///
/// - each of its joins becomes one join per part that has the columns, unmeasured. A join that
///   pointed at the combined table is only possible for a part, which holds some of its keys.
/// - a column the analyst retyped keeps that type in each part.
///
/// The role scores and the evidence that named the combination do not: they were measured on the
/// combined rows. The role itself stays, for the analyst to change.
fn split(m: &mut Model, name: &str) -> Result<(), EditError> {
    let at = dataset_index(m, name)?;
    let Some(combination) = m.datasets[at].meta.combination.clone() else {
        return err(format!("{name} is not combined from other tables"));
    };
    if combination.parts.is_empty() {
        return err(format!("{name} names no tables to split into"));
    }
    for part in &combination.parts {
        dataset_index(m, part)?;
    }
    let combined = m.datasets.remove(at);
    for part in &combination.parts {
        let d = dataset_mut(m, part)?;
        d.meta.combined_into = None;
        d.meta.role_scores = None;
        d.meta.role_evidence.clear();
        // The analyst's own role for the part outranks the one they gave the combined table.
        if combined.meta.decided_by == DecidedBy::Analyst && d.meta.decided_by != DecidedBy::Analyst
        {
            d.meta.role = combined.meta.role;
        }
        d.meta.decided_by = DecidedBy::Analyst;
        for f in &mut d.fields {
            let retyped = combined
                .fields
                .iter()
                .find(|c| c.name == f.name && c.meta.decided_by == DecidedBy::Analyst);
            if let Some(c) = retyped.filter(|_| f.meta.decided_by != DecidedBy::Analyst) {
                f.meta.finetype.clone_from(&c.meta.finetype);
                f.meta.decided_by = DecidedBy::Analyst;
            }
        }
    }
    let (theirs, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut m.relationships)
        .into_iter()
        .partition(|r| r.from == name || r.to == name);
    m.relationships = kept;
    for r in theirs {
        // A join of the combined table to itself has no one part to go to on each side.
        if r.from == r.to {
            continue;
        }
        for part in &combination.parts {
            let mut carried = r.clone();
            let columns = if r.from == name {
                carried.from.clone_from(part);
                &r.from_columns
            } else {
                carried.to.clone_from(part);
                carried.meta.grade = Grade::Possible;
                &r.to_columns
            };
            let d = &m.datasets[dataset_index(m, part)?];
            let has_columns = columns
                .iter()
                .all(|c| d.fields.iter().any(|f| f.name == *c));
            if !has_columns || m.relationships.iter().any(|x| same_join(x, &carried)) {
                continue;
            }
            let base = format!("{}_{}", carried.from, carried.to);
            carried.name = unique_name(&base, &m.relationships, &m.meta.rejected);
            carried.meta.verified = Verified::Unmeasured;
            carried.meta.evidence = empty_evidence();
            carried.meta.warning = None;
            carried.meta.decided_by = DecidedBy::Analyst;
            // The step joins the combined table, so it is none of the parts'.
            carried.meta.materialised_step = None;
            carried.meta.left_clean_step = None;
            carried.meta.right_clean_step = None;
            m.relationships.push(carried);
        }
    }
    Ok(())
}

/// `base`, or `base_2`, `base_3`... when a kept or rejected relationship already has the name.
pub(crate) fn unique_name(base: &str, kept: &[Relationship], rejected: &[Relationship]) -> String {
    let taken = |n: &str| kept.iter().chain(rejected).any(|r| r.name == n);
    let mut name = base.to_string();
    let mut n = 2;
    while taken(&name) {
        name = format!("{base}_{n}");
        n += 1;
    }
    name
}

/// Why `after` strands a folded table or a combination's parts that `before` did not, if it does:
/// see [`stranded_folds`] and [`stranded_parts`].
///
/// # Errors
///
/// The first newly stranded fold, naming the table to unfold and its host; or else the parts of
/// the first combination whose rows `after` leaves in no table, naming each part.
pub fn refuse_new_strands(before: &Model, after: &Model) -> Result<(), EditError> {
    let had = stranded_folds(before);
    if let Some((inner, host)) = stranded_folds(after).into_iter().find(|s| !had.contains(s)) {
        return err(format!(
            "{inner} is folded into {host}, which would have no table of its own: \
             unfold {inner} from {host} first"
        ));
    }
    let had = stranded_parts(before);
    let new: Vec<_> = stranded_parts(after)
        .into_iter()
        .filter(|s| !had.contains(s))
        .collect();
    let Some((_, combined)) = new.first() else {
        return Ok(());
    };
    let parts: Vec<&str> = new
        .iter()
        .filter(|(_, c)| c == combined)
        .map(|(part, _)| part.as_str())
        .collect();
    // The last clause names what to undo: a removal, a leaving-out, or the host's.
    let host = |h: &str| match after.datasets.iter().find(|d| d.name == h) {
        Some(d) if d.meta.excluded => format!("bring {h} back first"),
        _ => format!("keep {h} in the model"),
    };
    let (why, remedy) = match after.datasets.iter().find(|d| d.name == *combined) {
        Some(d) if d.meta.excluded => (
            "which would have no table of its own".to_string(),
            format!("bring {combined} back first"),
        ),
        Some(d) => match d.meta.folded_into.as_deref() {
            Some(h) => (
                format!("which is folded into {h}, which would have no table of its own"),
                host(h),
            ),
            None => (
                "which would have no table of its own".to_string(),
                format!("keep {combined} in the model"),
            ),
        },
        None => (
            "which would have no table of its own".to_string(),
            format!("keep {combined} in the model"),
        ),
    };
    err(format!(
        "{} {} combined into {combined}, {why}, so their rows would reach no table: {remedy}",
        and_list(&parts),
        if parts.len() == 1 { "is" } else { "are" },
    ))
}

/// `names` as prose: `a`, `a and b`, or `a, b and c`.
fn and_list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Each kept table folded into a host that has no silver table of its own, as `(table, host)`:
/// a host left out, folded itself, one part of a combination, or not in the model. Only a host with its own silver table
/// joins its folds in, so a stranded table's columns and failed values reach no silver table.
#[must_use]
pub fn stranded_folds(m: &Model) -> Vec<(String, String)> {
    m.datasets
        .iter()
        .filter(|d| !d.meta.excluded)
        .filter_map(|d| {
            let host = d.meta.folded_into.as_deref()?;
            (!has_own_table(m, host)).then(|| (d.name.clone(), host.to_string()))
        })
        .collect()
}

/// Each kept part of a combination whose rows reach no silver table, as `(part, combined)`: the
/// combined table is left out or not in the model, or is folded into a host with no table of its
/// own. A part has no silver table, and its rows reach one only through the combined table's or,
/// when the combined table is folded, through its host's, so a stranded part's rows reach none.
#[must_use]
pub fn stranded_parts(m: &Model) -> Vec<(String, String)> {
    m.datasets
        .iter()
        .filter(|d| !d.meta.excluded)
        .filter_map(|d| {
            let combined = d.meta.combined_into.as_deref()?;
            (!reaches_a_table(m, combined)).then(|| (d.name.clone(), combined.to_string()))
        })
        .collect()
}

/// Whether the rows of the dataset `name` land in a silver table: its own, or the host's it is
/// folded into.
fn reaches_a_table(m: &Model, name: &str) -> bool {
    m.datasets.iter().any(|d| {
        d.name == name
            && !d.meta.excluded
            && match d.meta.folded_into.as_deref() {
                Some(host) => has_own_table(m, host),
                None => d.has_own_table(),
            }
    })
}

/// Whether `m` has a dataset named `name` with a silver table of its own.
fn has_own_table(m: &Model, name: &str) -> bool {
    m.datasets
        .iter()
        .any(|d| d.name == name && d.has_own_table())
}

fn dataset_index(m: &Model, name: &str) -> Result<usize, EditError> {
    match m.datasets.iter().position(|d| d.name == name) {
        Some(i) => Ok(i),
        None => err(format!("no dataset named {name}")),
    }
}

fn dataset_mut<'a>(m: &'a mut Model, name: &str) -> Result<&'a mut crate::Dataset, EditError> {
    let i = dataset_index(m, name)?;
    Ok(&mut m.datasets[i])
}

fn relationship_index(m: &Model, name: &str) -> Result<usize, EditError> {
    match m.relationships.iter().position(|r| r.name == name) {
        Some(i) => Ok(i),
        None => err(format!("no relationship named {name}")),
    }
}

fn relationship_mut<'a>(m: &'a mut Model, name: &str) -> Result<&'a mut Relationship, EditError> {
    let i = relationship_index(m, name)?;
    Ok(&mut m.relationships[i])
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::{
        apply, read, write, Dataset, DatasetMeta, DecidedBy, Edit, JoinMetaUpdate, JoinSync,
        KeyCleaning, KeyMapping, KeyNormalise, Model, ModelMeta, Role,
    };

    fn flights_airports_model() -> Model {
        let dataset = |name: &str| Dataset {
            name: name.to_string(),
            description: None,
            metrics: Vec::new(),
            extras: BTreeMap::new(),
            source: format!("{name}.csv"),
            primary_key: Vec::new(),
            fields: Vec::new(),
            meta: DatasetMeta {
                role: Role::Entity,
                role_evidence: Vec::new(),
                role_scores: None,
                folded_into: None,
                fold_column: None,
                combined_into: None,
                combination: None,
                excluded: false,
                decided_by: DecidedBy::Analyst,
                source_file: format!("{name}.csv"),
                source_part: None,
                rows: Some(10),
                other: serde_json::Map::new(),
            },
            other_extensions: Vec::new(),
        };
        Model {
            name: "aviation".to_string(),
            description: None,
            metrics: Vec::new(),
            extras: BTreeMap::new(),
            datasets: vec![dataset("flights"), dataset("airports")],
            relationships: Vec::new(),
            meta: ModelMeta {
                generator: "test".to_string(),
                pass: None,
                typing: None,
                sample_rows: None,
                rejected: Vec::new(),
                skipped_sources: Vec::new(),
                other: serde_json::Map::new(),
            },
            other_extensions: Vec::new(),
        }
    }

    #[test]
    fn key_cleaning_and_join_meta_roundtrip_and_legacy_yaml_reads_none() {
        let legacy_yaml = include_str!("../fixtures/retail_extract/model.ossie.yaml");
        let legacy = read(legacy_yaml).expect("legacy model reads");
        for rel in &legacy.relationships {
            assert_eq!(rel.meta.materialised_step, None);
            assert_eq!(rel.meta.join_kind, None);
            assert_eq!(rel.meta.prefix, None);
            assert_eq!(rel.meta.left_clean_step, None);
            assert_eq!(rel.meta.right_clean_step, None);
            assert_eq!(rel.meta.key_cleaning, None);
        }

        let cleaning = KeyCleaning {
            normalise: KeyNormalise {
                trim_spaces: true,
                ignore_case: true,
                strip_accents: false,
                ignore_whitespace: false,
            },
            left_mappings: vec![KeyMapping {
                column: "origin".to_string(),
                from: "NYC".to_string(),
                to: "JFK".to_string(),
            }],
            right_mappings: Vec::new(),
            left_exclude_values: BTreeMap::from([("origin".to_string(), vec!["XK".to_string()])]),
            right_exclude_values: BTreeMap::new(),
            left_exclude_nulls: false,
            right_exclude_nulls: true,
        };
        let model = apply(
            &flights_airports_model(),
            &Edit::SyncJoin(Box::new(JoinSync {
                from: "flights".to_string(),
                to: "airports".to_string(),
                from_columns: vec!["origin".to_string()],
                to_columns: vec!["code".to_string()],
                join_kind: Some("left".to_string()),
                prefix: Some("orig_".to_string()),
                materialised_step: Some("flights_joined_airports".to_string()),
                left_clean_step: Some("flights_clean_keys".to_string()),
                right_clean_step: Some("airports_clean_keys".to_string()),
                key_cleaning: Some(cleaning.clone()),
            })),
        )
        .expect("sync join applies");

        let yaml = write(&model);
        let reread = read(&yaml).expect("model with join metadata rereads");
        let rel = &reread.relationships[0];
        assert_eq!(
            rel.meta.materialised_step.as_deref(),
            Some("flights_joined_airports")
        );
        assert_eq!(rel.meta.join_kind.as_deref(), Some("left"));
        assert_eq!(rel.meta.prefix.as_deref(), Some("orig_"));
        assert_eq!(
            rel.meta.left_clean_step.as_deref(),
            Some("flights_clean_keys")
        );
        assert_eq!(
            rel.meta.right_clean_step.as_deref(),
            Some("airports_clean_keys")
        );
        assert_eq!(rel.meta.key_cleaning, Some(cleaning));
    }

    #[test]
    fn sync_join_upserts_matching_join_and_appends_distinct_key_pairs() {
        let base = apply(
            &flights_airports_model(),
            &Edit::AddJoin {
                from: "flights".to_string(),
                from_columns: vec!["origin".to_string()],
                to: "airports".to_string(),
                to_columns: vec!["code".to_string()],
            },
        )
        .expect("add origin join");

        // Upsert by matching (from, to, from_columns, to_columns).
        let synced = apply(
            &base,
            &Edit::SyncJoin(Box::new(JoinSync {
                from: "flights".to_string(),
                to: "airports".to_string(),
                from_columns: vec!["origin".to_string()],
                to_columns: vec!["code".to_string()],
                join_kind: Some("inner".to_string()),
                prefix: Some("orig_".to_string()),
                materialised_step: Some("flights_joined_airports".to_string()),
                left_clean_step: None,
                right_clean_step: None,
                key_cleaning: None,
            })),
        )
        .expect("sync existing origin join");
        assert_eq!(synced.relationships.len(), 1);
        assert_eq!(
            synced.relationships[0].meta.materialised_step.as_deref(),
            Some("flights_joined_airports")
        );
        assert_eq!(
            synced.relationships[0].meta.join_kind.as_deref(),
            Some("inner")
        );

        // Upsert by matching materialised_step updates keys and metadata in place.
        let updated = apply(
            &synced,
            &Edit::SyncJoin(Box::new(JoinSync {
                from: "flights".to_string(),
                to: "airports".to_string(),
                from_columns: vec!["origin".to_string()],
                to_columns: vec!["code".to_string()],
                join_kind: Some("left".to_string()),
                prefix: None,
                materialised_step: Some("flights_joined_airports".to_string()),
                left_clean_step: Some("flights_clean_keys".to_string()),
                right_clean_step: None,
                key_cleaning: None,
            })),
        )
        .expect("sync by materialised_step");
        assert_eq!(updated.relationships.len(), 1);
        assert_eq!(
            updated.relationships[0].meta.join_kind.as_deref(),
            Some("left")
        );
        assert_eq!(
            updated.relationships[0].meta.left_clean_step.as_deref(),
            Some("flights_clean_keys")
        );

        // Same (from, to) with distinct (from_columns, to_columns) appends a second relationship.
        let both = apply(
            &updated,
            &Edit::SyncJoin(Box::new(JoinSync {
                from: "flights".to_string(),
                to: "airports".to_string(),
                from_columns: vec!["dest".to_string()],
                to_columns: vec!["code".to_string()],
                join_kind: Some("left".to_string()),
                prefix: Some("dest_".to_string()),
                materialised_step: Some("flights_joined_airports_on_dest".to_string()),
                left_clean_step: Some("flights_dest_clean_keys".to_string()),
                right_clean_step: None,
                key_cleaning: None,
            })),
        )
        .expect("append dest join");
        assert_eq!(both.relationships.len(), 2);
        assert_eq!(both.relationships[0].from_columns, vec!["origin"]);
        assert_eq!(both.relationships[1].from_columns, vec!["dest"]);
        assert_eq!(
            both.relationships[1].meta.materialised_step.as_deref(),
            Some("flights_joined_airports_on_dest")
        );
        assert_ne!(both.relationships[0].name, both.relationships[1].name);
    }

    #[test]
    fn update_join_meta_updates_fields_without_disturbing_other_metadata() {
        let mut base = apply(
            &flights_airports_model(),
            &Edit::AddJoin {
                from: "flights".to_string(),
                from_columns: vec!["origin".to_string()],
                to: "airports".to_string(),
                to_columns: vec!["code".to_string()],
            },
        )
        .expect("add join");
        base.relationships[0].meta.cardinality = "N:1".to_string();
        base.relationships[0].meta.evidence.value_overlap = 0.94;
        base.relationships[0].meta.warning = Some("2 orphans".to_string());
        base.relationships[0]
            .meta
            .other
            .insert("custom_key".to_string(), serde_json::json!("keep"));
        let rel_name = base.relationships[0].name.clone();

        let cleaning = KeyCleaning {
            normalise: KeyNormalise {
                trim_spaces: true,
                ..KeyNormalise::default()
            },
            ..KeyCleaning::default()
        };
        let updated = apply(
            &base,
            &Edit::UpdateJoinMeta(Box::new(JoinMetaUpdate {
                relationship: rel_name,
                join_kind: Some("full".to_string()),
                prefix: Some("ap_".to_string()),
                materialised_step: Some("flights_joined_airports".to_string()),
                left_clean_step: Some("flights_clean_keys".to_string()),
                right_clean_step: Some("airports_clean_keys".to_string()),
                key_cleaning: Some(cleaning.clone()),
            })),
        )
        .expect("update join meta");

        let rel = &updated.relationships[0];
        assert_eq!(rel.from, "flights");
        assert_eq!(rel.to, "airports");
        assert_eq!(rel.from_columns, vec!["origin"]);
        assert_eq!(rel.to_columns, vec!["code"]);
        assert_eq!(rel.meta.cardinality, "N:1");
        assert_eq!(rel.meta.evidence.value_overlap, 0.94);
        assert_eq!(rel.meta.warning.as_deref(), Some("2 orphans"));
        assert_eq!(
            rel.meta.other.get("custom_key"),
            Some(&serde_json::json!("keep"))
        );
        assert_eq!(rel.meta.join_kind.as_deref(), Some("full"));
        assert_eq!(rel.meta.prefix.as_deref(), Some("ap_"));
        assert_eq!(
            rel.meta.materialised_step.as_deref(),
            Some("flights_joined_airports")
        );
        assert_eq!(
            rel.meta.left_clean_step.as_deref(),
            Some("flights_clean_keys")
        );
        assert_eq!(
            rel.meta.right_clean_step.as_deref(),
            Some("airports_clean_keys")
        );
        assert_eq!(rel.meta.key_cleaning, Some(cleaning));
    }

    #[test]
    fn sync_join_rejects_empty_keys_even_for_cross_and_output_validates_against_schema() {
        let err = apply(
            &flights_airports_model(),
            &Edit::SyncJoin(Box::new(JoinSync {
                from: "flights".to_string(),
                to: "airports".to_string(),
                from_columns: Vec::new(),
                to_columns: Vec::new(),
                join_kind: Some("cross".to_string()),
                prefix: None,
                materialised_step: Some("flights_joined_airports".to_string()),
                left_clean_step: None,
                right_clean_step: None,
                key_cleaning: None,
            })),
        )
        .expect_err("empty columns must be rejected even for cross joins");
        assert!(err.to_string().contains("non-zero"), "{err}");

        let synced = apply(
            &flights_airports_model(),
            &Edit::SyncJoin(Box::new(JoinSync {
                from: "flights".to_string(),
                to: "airports".to_string(),
                from_columns: vec!["origin".to_string()],
                to_columns: vec!["code".to_string()],
                join_kind: Some("left".to_string()),
                prefix: Some("orig_".to_string()),
                materialised_step: Some("flights_joined_airports".to_string()),
                left_clean_step: None,
                right_clean_step: None,
                key_cleaning: None,
            })),
        )
        .expect("valid sync join applies");
        let issues = crate::validate(&write(&synced));
        assert!(
            issues.is_empty(),
            "synced model must validate cleanly against Ossie schema: {issues:?}"
        );
    }

    #[test]
    fn sync_join_guards_materialised_step_and_records_rejected_old_join_on_key_change() {
        let first = apply(
            &flights_airports_model(),
            &Edit::SyncJoin(Box::new(JoinSync {
                from: "flights".to_string(),
                to: "airports".to_string(),
                from_columns: vec!["origin".to_string()],
                to_columns: vec!["code".to_string()],
                join_kind: Some("left".to_string()),
                prefix: Some("orig_".to_string()),
                materialised_step: Some("flights_joined_airports".to_string()),
                left_clean_step: None,
                right_clean_step: None,
                key_cleaning: None,
            })),
        )
        .expect("sync first step");

        // A second materialised step on the same key pair appends instead of clobbering the first.
        let second = apply(
            &first,
            &Edit::SyncJoin(Box::new(JoinSync {
                from: "flights".to_string(),
                to: "airports".to_string(),
                from_columns: vec!["origin".to_string()],
                to_columns: vec!["code".to_string()],
                join_kind: Some("inner".to_string()),
                prefix: Some("orig2_".to_string()),
                materialised_step: Some("flights_joined_airports_2".to_string()),
                left_clean_step: None,
                right_clean_step: None,
                key_cleaning: None,
            })),
        )
        .expect("sync second step on same keys");
        assert_eq!(second.relationships.len(), 2);
        assert_eq!(
            second.relationships[0].meta.materialised_step.as_deref(),
            Some("flights_joined_airports")
        );
        assert_eq!(
            second.relationships[1].meta.materialised_step.as_deref(),
            Some("flights_joined_airports_2")
        );

        // Changing keys on an existing materialised_step rejects the old join, resets evidence
        // and verified status, and prevents merge_discovery from resurrecting the old join.
        let mut measured = first.clone();
        measured.relationships[0].meta.verified = crate::Verified::Full;
        measured.relationships[0].meta.evidence.value_overlap = 0.95;
        measured.relationships[0].meta.evidence.child_rows = 100;

        let changed = apply(
            &measured,
            &Edit::SyncJoin(Box::new(JoinSync {
                from: "flights".to_string(),
                to: "airports".to_string(),
                from_columns: vec!["dest".to_string()],
                to_columns: vec!["code".to_string()],
                join_kind: Some("left".to_string()),
                prefix: Some("dest_".to_string()),
                materialised_step: Some("flights_joined_airports".to_string()),
                left_clean_step: None,
                right_clean_step: None,
                key_cleaning: None,
            })),
        )
        .expect("key-changing sync join");

        assert_eq!(changed.relationships.len(), 1);
        assert_eq!(changed.relationships[0].from_columns, vec!["dest"]);
        assert_eq!(
            changed.relationships[0].meta.verified,
            crate::Verified::Unmeasured
        );
        assert_eq!(changed.relationships[0].meta.evidence.value_overlap, 0.0);
        assert_eq!(changed.relationships[0].meta.evidence.child_rows, 0);
        assert_eq!(changed.meta.rejected.len(), 1);
        assert_eq!(changed.meta.rejected[0].from_columns, vec!["origin"]);
        assert_eq!(changed.meta.rejected[0].meta.decided_by, DecidedBy::Analyst);

        let mut proposed = first;
        proposed.relationships[0].meta.decided_by = DecidedBy::Dovetail;
        let merged = crate::merge_discovery(&changed, &proposed);
        assert_eq!(
            merged.relationships.len(),
            1,
            "merge_discovery must not re-add the replaced origin join"
        );
        assert_eq!(merged.relationships[0].from_columns, vec!["dest"]);
    }
}

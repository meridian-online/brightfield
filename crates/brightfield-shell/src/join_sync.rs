//! Synced two-tier join materialisation, in-place SQL rewrites with schema
//! guard, unshared clean-step pruning, and bidirectional Grid-to-Model sync.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use brightfield_engine::join_profile::{
    describe_query_columns, JoinCleaningSpec, JoinKeyMapping, JoinKind, JoinNormaliseFlags,
};
use brightfield_model::panel_capture::{
    dashboard_file, join_dashboard_file, table_dashboard_file, CHARTS_DIR, DASHBOARDS_DIR,
};
use brightfield_ossie::{
    apply, Edit, JoinMetaUpdate, JoinSync, KeyCleaning, KeyMapping, KeyNormalise, Model,
    Relationship,
};

use crate::join_sql::{
    clean_step_sql, disambiguate_clean_step_name, disambiguate_join_step_name,
    materialised_join_sql, parse_brightfield_clean_keys_header, parse_join_step_metadata,
    BrightfieldCleanKeysHeader, BrightfieldJoinHeader, CleanSide,
};
use crate::operation::{
    record_sql_with_metadata, record_step_with_metadata, remove_step, reorder_step_before,
    rewrite_sql, StepMetadata, StepRemoval, StepRequest,
};
use crate::run::Runner;

const PRE_JOIN_TAGS: &[&str] = &["plumbing", "pre-join"];

fn join_step_metadata() -> StepMetadata<'static> {
    StepMetadata {
        stage: Some("join"),
        group: None,
        tags: &[],
    }
}

fn pre_join_clean_metadata(group: &str) -> StepMetadata<'_> {
    StepMetadata {
        stage: Some("join"),
        group: Some(group),
        tags: PRE_JOIN_TAGS,
    }
}

/// Synthetic CTE names used during read-only schema-guard `DESCRIBE` checks so
/// unrun clean steps can be evaluated over the existing source tables without
/// colliding with existing table names
/// (`in_place_rewrite_preserves_step_and_guards_schema_breaking_edits`).
const GUARD_LEFT_CLEAN_CTE: &str = "__bf_guard_left_clean";
const GUARD_RIGHT_CLEAN_CTE: &str = "__bf_guard_right_clean";

/// Configuration for materialising a model relationship or rewriting an
/// existing committed join step in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinCommitConfig {
    pub left_table: String,
    pub right_table: String,
    pub kind: JoinKind,
    pub left_columns: Vec<String>,
    pub right_columns: Vec<String>,
    pub condition: Option<String>,
    pub prefix: Option<String>,
    pub key_cleaning: KeyCleaning,
    /// Optional explicit name for the materialised join step on initial
    /// creation; when `None`, the name is disambiguated automatically.
    pub step_name: Option<String>,
}

impl JoinCommitConfig {
    /// Build a commit configuration from an Ossie [`Relationship`].
    #[must_use]
    pub fn from_relationship(rel: &Relationship) -> Self {
        let kind = rel
            .meta
            .join_kind
            .as_deref()
            .and_then(JoinKind::parse)
            .unwrap_or(JoinKind::Left);
        Self {
            left_table: rel.from.clone(),
            right_table: rel.to.clone(),
            kind,
            left_columns: rel.from_columns.clone(),
            right_columns: rel.to_columns.clone(),
            condition: None,
            prefix: rel.meta.prefix.clone(),
            key_cleaning: rel.meta.key_cleaning.clone().unwrap_or_default(),
            step_name: rel.meta.materialised_step.clone(),
        }
    }

    /// Build a commit configuration from a parsed [`BrightfieldJoinHeader`].
    #[must_use]
    pub fn from_header(header: &BrightfieldJoinHeader) -> Self {
        let kind = JoinKind::parse(&header.kind).unwrap_or(JoinKind::Left);
        Self {
            left_table: header.left_table.clone(),
            right_table: header.right_table.clone(),
            kind,
            left_columns: header.left_columns.clone(),
            right_columns: header.right_columns.clone(),
            condition: header.condition.clone(),
            prefix: header.prefix.clone(),
            key_cleaning: header.key_cleaning.clone().unwrap_or_default(),
            step_name: None,
        }
    }

    fn trimmed_condition(&self) -> Option<&str> {
        if self.kind == JoinKind::Cross {
            return None;
        }
        self.condition
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn effective_prefix(&self) -> Option<String> {
        if !self.kind.includes_right_columns() {
            return None;
        }
        self.prefix
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    fn is_using_layout(&self) -> bool {
        self.kind != JoinKind::Cross
            && self.trimmed_condition().is_none()
            && !self.left_columns.is_empty()
            && self.left_columns.len() == self.right_columns.len()
            && self
                .left_columns
                .iter()
                .zip(&self.right_columns)
                .all(|(l, r)| l.eq_ignore_ascii_case(r))
    }

    fn needs_left_clean(&self) -> bool {
        self.kind != JoinKind::Cross && self.key_cleaning.needs_left_clean()
    }

    fn needs_right_clean(&self) -> bool {
        self.kind != JoinKind::Cross && self.key_cleaning.needs_right_clean()
    }

    fn has_symmetric_normalise(&self) -> bool {
        self.kind != JoinKind::Cross && self.key_cleaning.normalise.any()
    }

    fn validate(&self) -> Result<(), String> {
        if self.left_table.trim().is_empty() || self.right_table.trim().is_empty() {
            return Err("a join requires both a left and a right table".to_string());
        }
        if self.kind.needs_keys()
            && self.trimmed_condition().is_none()
            && (self.left_columns.is_empty() || self.left_columns.len() != self.right_columns.len())
        {
            return Err(format!(
                "a {} join between {} and {} requires matching key columns or a custom condition",
                self.kind.as_str(),
                self.left_table,
                self.right_table
            ));
        }
        Ok(())
    }

    fn to_clean_header(&self, side: CleanSide) -> BrightfieldCleanKeysHeader {
        match side {
            CleanSide::Left => BrightfieldCleanKeysHeader {
                source_table: self.left_table.clone(),
                side,
                key_columns: self.left_columns.clone(),
                normalise: self.key_cleaning.normalise,
                mappings: self.key_cleaning.left_mappings.clone(),
                exclude_values: self.key_cleaning.left_exclude_values.clone(),
                exclude_nulls: self.key_cleaning.left_exclude_nulls,
            },
            CleanSide::Right => BrightfieldCleanKeysHeader {
                source_table: self.right_table.clone(),
                side,
                key_columns: self.right_columns.clone(),
                normalise: self.key_cleaning.normalise,
                mappings: self.key_cleaning.right_mappings.clone(),
                exclude_values: self.key_cleaning.right_exclude_values.clone(),
                exclude_nulls: self.key_cleaning.right_exclude_nulls,
            },
        }
    }

    fn to_join_header(
        &self,
        left_clean_step: Option<String>,
        right_clean_step: Option<String>,
    ) -> BrightfieldJoinHeader {
        let is_cross = self.kind == JoinKind::Cross;
        BrightfieldJoinHeader {
            left_table: self.left_table.clone(),
            right_table: self.right_table.clone(),
            kind: self.kind.as_str().to_string(),
            left_columns: if is_cross {
                Vec::new()
            } else {
                self.left_columns.clone()
            },
            right_columns: if is_cross {
                Vec::new()
            } else {
                self.right_columns.clone()
            },
            condition: self.trimmed_condition().map(str::to_string),
            prefix: self.effective_prefix(),
            left_clean_step: if is_cross { None } else { left_clean_step },
            right_clean_step: if is_cross { None } else { right_clean_step },
            key_cleaning: if is_cross || self.key_cleaning.is_empty() {
                None
            } else {
                Some(self.key_cleaning.clone())
            },
            using_layout: self.is_using_layout(),
        }
    }
}

/// Outcome of materialising or rewriting a join step in a Protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialiseResult {
    pub step_name: String,
    pub left_clean_step: Option<String>,
    pub right_clean_step: Option<String>,
    pub relationship_name: Option<String>,
}

/// Outcome of recording a Grid join step (with optional pre-join key-cleaning
/// steps) and attempting to sync the relationship back into `model.ossie.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridJoinRecordResult {
    pub materialised: MaterialiseResult,
    pub model_synced: bool,
    pub sync_warning: Option<String>,
}

/// Result of checking whether rewriting a committed join step breaks
/// downstream steps or saved charts/dashboards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaGuardResult {
    /// No downstream step or chart references any column dropped by the rewrite.
    Ok,
    /// One or more downstream steps or charts reference columns removed by the rewrite.
    NeedsConfirmation {
        removed_columns: Vec<String>,
        affected_steps: Vec<String>,
        affected_charts: Vec<String>,
    },
}

/// Steps and downstream readers inspected before dropping a model relationship's
/// materialised Protocol steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropJoinPlan {
    pub materialised_step: Option<String>,
    pub clean_steps: Vec<String>,
    pub downstream_readers: Vec<String>,
}

/// Convert engine [`JoinCleaningSpec`] into Ossie [`KeyCleaning`].
#[must_use]
pub fn cleaning_spec_to_ossie(spec: &JoinCleaningSpec) -> KeyCleaning {
    KeyCleaning {
        normalise: KeyNormalise {
            trim_spaces: spec.normalise.trim_spaces,
            ignore_case: spec.normalise.ignore_case,
            strip_accents: spec.normalise.strip_accents,
            ignore_whitespace: spec.normalise.ignore_whitespace,
        },
        left_mappings: spec
            .left_mappings
            .iter()
            .map(|m| KeyMapping {
                column: m.column.clone(),
                from: m.from.clone(),
                to: m.to.clone(),
            })
            .collect(),
        right_mappings: spec
            .right_mappings
            .iter()
            .map(|m| KeyMapping {
                column: m.column.clone(),
                from: m.from.clone(),
                to: m.to.clone(),
            })
            .collect(),
        left_exclude_values: spec.left_exclude_values.clone(),
        right_exclude_values: spec.right_exclude_values.clone(),
        left_exclude_nulls: spec.left_exclude_nulls,
        right_exclude_nulls: spec.right_exclude_nulls,
    }
}

/// Convert Ossie [`KeyCleaning`] into engine [`JoinCleaningSpec`].
#[must_use]
pub fn ossie_to_cleaning_spec(clean: &KeyCleaning) -> JoinCleaningSpec {
    JoinCleaningSpec {
        normalise: JoinNormaliseFlags {
            trim_spaces: clean.normalise.trim_spaces,
            ignore_case: clean.normalise.ignore_case,
            strip_accents: clean.normalise.strip_accents,
            ignore_whitespace: clean.normalise.ignore_whitespace,
        },
        left_mappings: clean
            .left_mappings
            .iter()
            .map(|m| JoinKeyMapping {
                column: m.column.clone(),
                from: m.from.clone(),
                to: m.to.clone(),
            })
            .collect(),
        right_mappings: clean
            .right_mappings
            .iter()
            .map(|m| JoinKeyMapping {
                column: m.column.clone(),
                from: m.from.clone(),
                to: m.to.clone(),
            })
            .collect(),
        left_exclude_values: clean.left_exclude_values.clone(),
        right_exclude_values: clean.right_exclude_values.clone(),
        left_exclude_nulls: clean.left_exclude_nulls,
        right_exclude_nulls: clean.right_exclude_nulls,
    }
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn load_manifest(dir: &Path) -> Result<arc::spec::Manifest, String> {
    arc::spec::Manifest::load(dir).map_err(|e| format!("could not load arcform.yaml: {e}"))
}

fn manifest_step_names(manifest: &arc::spec::Manifest) -> BTreeSet<String> {
    manifest
        .in_run_order()
        .into_iter()
        .map(|s| s.name.clone())
        .collect()
}

fn attach_read_only(dir: &Path) -> Result<Option<duckdb::Connection>, String> {
    let db = arc::spec::protocol_db_path(dir).map_err(|e| e.to_string())?;
    if !db.is_file() {
        return Ok(None);
    }
    let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
    let escaped = db.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!(
        "ATTACH '{escaped}' AS __run (READ_ONLY); USE __run;"
    ))
    .map_err(|e| format!("{}: {e}", db.display()))?;
    Ok(Some(conn))
}

fn table_column_types(conn: &duckdb::Connection, table: &str) -> BTreeMap<String, String> {
    let sql = format!("SELECT * FROM {}", quote_ident(table));
    describe_query_columns(conn, &sql)
        .unwrap_or_default()
        .into_iter()
        .map(|(col, ty)| (col.to_ascii_lowercase(), ty))
        .collect()
}

fn key_pair_types_differ_on_conn(conn: &duckdb::Connection, cfg: &JoinCommitConfig) -> Vec<bool> {
    if !cfg.is_using_layout() {
        return Vec::new();
    }
    let left_types = table_column_types(conn, &cfg.left_table);
    let right_types = table_column_types(conn, &cfg.right_table);
    cfg.left_columns
        .iter()
        .zip(&cfg.right_columns)
        .map(|(l, r)| {
            match (
                left_types.get(&l.to_ascii_lowercase()),
                right_types.get(&r.to_ascii_lowercase()),
            ) {
                (Some(lt), Some(rt)) => !lt.eq_ignore_ascii_case(rt),
                _ => false,
            }
        })
        .collect()
}

fn key_pair_types_differ(dir: &Path, cfg: &JoinCommitConfig) -> Vec<bool> {
    if !cfg.is_using_layout() {
        return Vec::new();
    }
    match attach_read_only(dir) {
        Ok(Some(conn)) => key_pair_types_differ_on_conn(&conn, cfg),
        _ => Vec::new(),
    }
}

fn build_equality_condition(
    left_src: &str,
    right_src: &str,
    left_cols: &[String],
    right_cols: &[String],
) -> String {
    let ql = quote_ident(left_src);
    let qr = quote_ident(right_src);
    left_cols
        .iter()
        .zip(right_cols)
        .map(|(lc, rc)| format!("{ql}.{} = {qr}.{}", quote_ident(lc), quote_ident(rc)))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn extract_ctas_select(sql: &str) -> Result<String, String> {
    let mut offset = 0usize;
    for line in sql.split_inclusive('\n') {
        let trimmed = line.trim();
        offset += line.len();
        if trimmed.starts_with("CREATE OR REPLACE TABLE ") && trimmed.ends_with(" AS") {
            let body = sql[offset..].trim().trim_end_matches(';').trim();
            if body.is_empty() {
                return Err("generated SQL step has an empty SELECT body".to_string());
            }
            return Ok(body.to_string());
        }
    }
    Err("generated SQL step did not contain a CREATE OR REPLACE TABLE ... AS header".to_string())
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn text_mentions_ident(haystack: &str, ident: &str) -> bool {
    if ident.is_empty() {
        return false;
    }
    let hay_lower = haystack.to_ascii_lowercase();
    let needle = ident.to_ascii_lowercase();
    let bytes = hay_lower.as_bytes();
    let mut start = 0usize;
    while let Some(pos) = hay_lower[start..].find(&needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let before_ok = abs == 0 || !is_ident_byte(bytes[abs - 1]);
        let after_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        start = abs + needle.len().max(1);
    }
    false
}

fn value_mentions_table(value: &serde_yaml::Value, target: &str) -> bool {
    match value {
        serde_yaml::Value::String(s) => s.eq_ignore_ascii_case(target),
        serde_yaml::Value::Sequence(items) => items.iter().any(|v| value_mentions_table(v, target)),
        serde_yaml::Value::Mapping(map) => map.values().any(|v| value_mentions_table(v, target)),
        _ => false,
    }
}

fn step_text(dir: &Path, step: &arc::spec::Step) -> Option<String> {
    if let Some(rel) = step.sql.as_deref().or(step.check.as_deref()) {
        return std::fs::read_to_string(dir.join(rel)).ok();
    }
    step.with
        .as_ref()
        .and_then(|w| serde_yaml::to_string(w).ok())
}

fn step_reads_table(dir: &Path, step: &arc::spec::Step, target: &str) -> bool {
    if step.name.eq_ignore_ascii_case(target) {
        return false;
    }
    if let Some(rel) = step.sql.as_deref() {
        if let Ok(sql) = std::fs::read_to_string(dir.join(rel)) {
            if let Ok(parsed) = crate::generated::parse_sql_step(&step.name, &sql) {
                return parsed.reads.iter().any(|r| r.eq_ignore_ascii_case(target));
            }
            return text_mentions_ident(&sql, target);
        }
    }
    if let Some(rel) = step.check.as_deref() {
        if let Ok(sql) = std::fs::read_to_string(dir.join(rel)) {
            return text_mentions_ident(&sql, target);
        }
    }
    if let Some(with) = &step.with {
        return value_mentions_table(with, target);
    }
    false
}

fn step_readers_in_manifest(
    dir: &Path,
    manifest: &arc::spec::Manifest,
    target: &str,
) -> Vec<String> {
    manifest
        .leaves()
        .into_iter()
        .filter(|s| step_reads_table(dir, s, target))
        .map(|s| s.name.clone())
        .collect()
}

fn step_is_clean_keys(dir: &Path, manifest: &arc::spec::Manifest, name: &str) -> bool {
    manifest
        .leaves()
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .and_then(|s| s.sql.as_deref())
        .and_then(|rel| std::fs::read_to_string(dir.join(rel)).ok())
        .is_some_and(|sql| parse_brightfield_clean_keys_header(&sql).is_some())
}

fn find_existing_clean_steps(
    dir: &Path,
    manifest: &arc::spec::Manifest,
    model_opt: Option<&Model>,
    step_name: &str,
) -> (Option<String>, Option<String>) {
    let parsed_meta = manifest
        .leaves()
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(step_name))
        .and_then(|s| s.sql.as_deref())
        .and_then(|rel| std::fs::read_to_string(dir.join(rel)).ok())
        .and_then(|sql| parse_join_step_metadata(&sql));
    let rel_meta = model_opt.and_then(|model| {
        model.relationships.iter().find(|r| {
            r.meta
                .materialised_step
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(step_name))
        })
    });

    let left_clean = parsed_meta
        .as_ref()
        .and_then(|m| m.left_clean_step.clone())
        .or_else(|| rel_meta.and_then(|r| r.meta.left_clean_step.clone()))
        .or_else(|| {
            parsed_meta
                .as_ref()
                .map(|m| m.left_table.clone())
                .filter(|t| step_is_clean_keys(dir, manifest, t))
        });

    let right_clean = parsed_meta
        .as_ref()
        .and_then(|m| m.right_clean_step.clone())
        .or_else(|| rel_meta.and_then(|r| r.meta.right_clean_step.clone()))
        .or_else(|| {
            parsed_meta
                .as_ref()
                .map(|m| m.right_table.clone())
                .filter(|t| step_is_clean_keys(dir, manifest, t))
        });

    (left_clean, right_clean)
}

fn record_join_step_two_tier(
    runner: &Runner,
    dir: &Path,
    step_name: &str,
    cfg: &JoinCommitConfig,
    left_clean: Option<&str>,
    right_clean: Option<&str>,
) -> Result<(), String> {
    let is_cross = cfg.kind == JoinKind::Cross;
    if !cfg.has_symmetric_normalise() && cfg.trimmed_condition().is_none() {
        let left_src = if is_cross {
            cfg.left_table.as_str()
        } else {
            left_clean.unwrap_or(cfg.left_table.as_str())
        };
        let right_src = if is_cross {
            cfg.right_table.as_str()
        } else {
            right_clean.unwrap_or(cfg.right_table.as_str())
        };
        let mut args = vec![("kind".to_string(), cfg.kind.as_str().to_string())];
        if !is_cross {
            if cfg.is_using_layout() {
                args.push(("using".to_string(), cfg.left_columns.join(",")));
            } else {
                args.push((
                    "condition".to_string(),
                    build_equality_condition(
                        left_src,
                        right_src,
                        &cfg.left_columns,
                        &cfg.right_columns,
                    ),
                ));
            }
        }
        if cfg.kind.includes_right_columns() {
            if let Some(prefix) = cfg.effective_prefix() {
                args.push(("prefix".to_string(), prefix));
            } else if !is_cross && right_clean.is_some() {
                args.push(("prefix".to_string(), format!("{}_", cfg.right_table)));
            }
        }
        let req = StepRequest {
            long_name: "join-tables".to_string(),
            on: Some(left_src.to_string()),
            reads: vec![("other".to_string(), right_src.to_string())],
            args,
        };
        record_step_with_metadata(runner, dir, step_name, &req, &join_step_metadata()).map(|_| ())
    } else {
        let header = cfg.to_join_header(
            left_clean.map(str::to_string),
            right_clean.map(str::to_string),
        );
        let types_differ = key_pair_types_differ(dir, cfg);
        let sql = materialised_join_sql(step_name, &header, &types_differ);
        record_sql_with_metadata(runner, dir, &sql, step_name, &join_step_metadata()).map(|_| ())
    }
}

fn rollback_steps(runner: &Runner, dir: &Path, steps: &[String]) {
    for step in steps.iter().rev() {
        let _ = remove_step(runner, dir, step);
    }
}

fn rollback_clean_changes(
    runner: &Runner,
    dir: &Path,
    newly_created: &[String],
    rewritten_existing: &[(String, String)],
) {
    rollback_steps(runner, dir, newly_created);
    for (step, original_sql) in rewritten_existing.iter().rev() {
        let _ = rewrite_sql(runner, dir, step, original_sql);
    }
}

fn disambiguate_relationship_name(base: &str, used: &BTreeSet<String>) -> String {
    if !used.contains(base) {
        return base.to_string();
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{base}_{n}");
        if !used.contains(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

fn write_updated_model(dir: &Path, model: &Model) -> Result<(), String> {
    let model_path = dir.join(crate::discovery::MODEL_FILE);
    let foreign_kept = std::fs::read_to_string(&model_path)
        .ok()
        .and_then(|text| brightfield_ossie::read(&text).ok())
        .map(|existing| {
            let datasets: BTreeSet<&str> = model.datasets.iter().map(|d| d.name.as_str()).collect();
            let mut used_names: BTreeSet<String> =
                model.relationships.iter().map(|r| r.name.clone()).collect();
            let mut kept_rels = Vec::new();
            for mut r in existing.relationships {
                if datasets.contains(r.from.as_str()) && datasets.contains(r.to.as_str()) {
                    continue;
                }
                if used_names.contains(&r.name) {
                    r.name = disambiguate_relationship_name(&r.name, &used_names);
                }
                used_names.insert(r.name.clone());
                kept_rels.push(r);
            }
            kept_rels
        })
        .unwrap_or_default();
    let kept = crate::model_file::Kept {
        relationships: foreign_kept,
        roles: Vec::new(),
    };
    crate::discovery::write_model_file(dir, &crate::model_file::written(model, &kept))?;
    brightfield_protocol::HistoryStore::Arcform.refresh_latest_model(dir);
    Ok(())
}

fn update_model_for_materialised_join(
    model: &Model,
    rel_name: &str,
    step_name: &str,
    cfg: &JoinCommitConfig,
    left_clean_step: Option<String>,
    right_clean_step: Option<String>,
) -> Result<Model, String> {
    let mut updated = model.clone();
    let rel = updated
        .relationships
        .iter()
        .find(|r| r.name == rel_name)
        .ok_or_else(|| format!("the model has no relationship named {rel_name}"))?;
    let keys_changed = cfg.kind != JoinKind::Cross
        && !cfg.left_columns.is_empty()
        && cfg.left_columns.len() == cfg.right_columns.len()
        && (rel.from_columns != cfg.left_columns || rel.to_columns != cfg.right_columns);
    if keys_changed {
        updated = apply(
            &updated,
            &Edit::ChangeKeys {
                relationship: rel_name.to_string(),
                from_columns: cfg.left_columns.clone(),
                to_columns: cfg.right_columns.clone(),
            },
        )
        .map_err(|e| e.0)?;
    }
    let key_cleaning = if cfg.kind == JoinKind::Cross || cfg.key_cleaning.is_empty() {
        None
    } else {
        Some(cfg.key_cleaning.clone())
    };
    apply(
        &updated,
        &Edit::UpdateJoinMeta(Box::new(JoinMetaUpdate {
            relationship: rel_name.to_string(),
            join_kind: Some(cfg.kind.as_str().to_string()),
            prefix: cfg.effective_prefix(),
            materialised_step: Some(step_name.to_string()),
            left_clean_step,
            right_clean_step,
            key_cleaning,
        })),
    )
    .map_err(|e| e.0)
}

/// Materialise a model relationship as first-class Protocol step(s), run `arc`
/// to populate DuckDB, and write updated metadata into `model.ossie.yaml`.
///
/// # Errors
///
/// Returns an error if the relationship is missing, `arc` refuses to record or
/// run the steps, or `model.ossie.yaml` cannot be updated.
pub fn materialise_model_join(
    runner: &Runner,
    dir: &Path,
    model: &Model,
    rel_name: &str,
    cfg: &JoinCommitConfig,
) -> Result<(Model, MaterialiseResult), String> {
    cfg.validate()?;
    let rel = model
        .relationships
        .iter()
        .find(|r| r.name == rel_name)
        .ok_or_else(|| format!("the model has no relationship named {rel_name}"))?;

    let manifest = load_manifest(dir)?;
    let mut taken = manifest_step_names(&manifest);

    // If this relationship already points to an existing manifest step, rewrite it in place.
    if let Some(existing) = rel.meta.materialised_step.as_deref() {
        if manifest
            .leaves()
            .into_iter()
            .any(|s| s.name.eq_ignore_ascii_case(existing))
        {
            let (updated_opt, res) =
                rewrite_committed_join(runner, dir, Some(model), existing, cfg)?;
            let updated = updated_opt.unwrap_or_else(|| model.clone());
            return Ok((updated, res));
        }
    }

    let left_clean_step = cfg.needs_left_clean().then(|| {
        let name = disambiguate_clean_step_name(
            &cfg.left_table,
            cfg.left_columns.first().map(String::as_str),
            &taken,
        );
        taken.insert(name.clone());
        name
    });
    let right_clean_step = cfg.needs_right_clean().then(|| {
        let name = disambiguate_clean_step_name(
            &cfg.right_table,
            cfg.right_columns.first().map(String::as_str),
            &taken,
        );
        taken.insert(name.clone());
        name
    });
    let step_name = cfg
        .step_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !taken.iter().any(|t| t.eq_ignore_ascii_case(s)))
        .map_or_else(
            || {
                disambiguate_join_step_name(
                    &cfg.left_table,
                    &cfg.right_table,
                    cfg.left_columns.first().map(String::as_str),
                    &taken,
                )
            },
            str::to_string,
        );
    let clean_group = format!("join/{step_name}");
    let clean_meta = pre_join_clean_metadata(&clean_group);

    let mut created_steps = Vec::new();
    if let Some(name) = &left_clean_step {
        let sql = clean_step_sql(name, &cfg.to_clean_header(CleanSide::Left));
        record_sql_with_metadata(runner, dir, &sql, name, &clean_meta)?;
        created_steps.push(name.clone());
    }
    if let Some(name) = &right_clean_step {
        let sql = clean_step_sql(name, &cfg.to_clean_header(CleanSide::Right));
        if let Err(err) = record_sql_with_metadata(runner, dir, &sql, name, &clean_meta) {
            rollback_steps(runner, dir, &created_steps);
            return Err(err);
        }
        created_steps.push(name.clone());
    }

    if let Err(err) = record_join_step_two_tier(
        runner,
        dir,
        &step_name,
        cfg,
        left_clean_step.as_deref(),
        right_clean_step.as_deref(),
    ) {
        rollback_steps(runner, dir, &created_steps);
        return Err(err);
    }
    created_steps.push(step_name.clone());

    if let Err(err) = crate::own_files::run_preview(dir, runner) {
        rollback_steps(runner, dir, &created_steps);
        return Err(err);
    }

    let updated = update_model_for_materialised_join(
        model,
        rel_name,
        &step_name,
        cfg,
        left_clean_step.clone(),
        right_clean_step.clone(),
    )?;
    write_updated_model(dir, &updated)?;

    Ok((
        updated,
        MaterialiseResult {
            step_name,
            left_clean_step,
            right_clean_step,
            relationship_name: Some(rel_name.to_string()),
        },
    ))
}

fn collect_yaml_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_yaml_files(&path, out);
        } else if path.is_file() && path.extension().is_some_and(|ext| ext == "yaml") {
            out.push(path);
        }
    }
}

fn yaml_data_mentions_step(text: &str, step_name: &str) -> bool {
    let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(text) else {
        return false;
    };
    let Some(data) = doc.get("data").and_then(serde_yaml::Value::as_mapping) else {
        return false;
    };
    data.iter().any(|(k, v)| {
        k.as_str()
            .is_some_and(|key| key.eq_ignore_ascii_case(step_name))
            || value_mentions_table(v, step_name)
    })
}

fn relative_chart_label(dir: &Path, folder: &str, path: &Path) -> String {
    path.strip_prefix(dir)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|| {
            path.file_name()
                .and_then(|n| n.to_str())
                .map_or_else(|| folder.to_string(), |n| format!("{folder}/{n}"))
        })
}

/// Return `(relative_label, yaml_text)` for saved charts and dashboards under
/// `charts/` or `dashboards/` that read `step_name`.
fn step_chart_readers(dir: &Path, step_name: &str) -> Vec<(String, String)> {
    let mut readers = Vec::new();
    let expected_table_dash = table_dashboard_file(dir, step_name);
    let expected_dash = dashboard_file(dir, step_name);
    let expected_join_dash = join_dashboard_file(dir, step_name);
    for folder in [CHARTS_DIR, DASHBOARDS_DIR] {
        let mut paths = Vec::new();
        collect_yaml_files(&dir.join(folder), &mut paths);
        for path in paths {
            let path_matches =
                path == expected_table_dash || path == expected_dash || path == expected_join_dash;
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(_) if path_matches => String::new(),
                Err(_) => continue,
            };
            let reads = crate::protocol_panels::protocol_tables(&text);
            let targets_step = path_matches
                || reads.iter().any(|t| t.eq_ignore_ascii_case(step_name))
                || yaml_data_mentions_step(&text, step_name);
            if targets_step {
                readers.push((relative_chart_label(dir, folder, &path), text));
            }
        }
    }
    readers
}

fn step_downstream_readers(
    dir: &Path,
    manifest: &arc::spec::Manifest,
    step_name: &str,
) -> Vec<String> {
    let mut readers = step_readers_in_manifest(dir, manifest, step_name);
    for (rel_path, _) in step_chart_readers(dir, step_name) {
        readers.push(format!("chart/dashboard {rel_path}"));
    }
    readers
}

fn scan_affected_charts(dir: &Path, step_name: &str, removed_columns: &[String]) -> Vec<String> {
    step_chart_readers(dir, step_name)
        .into_iter()
        .filter(|(_, text)| {
            removed_columns
                .iter()
                .any(|col| text_mentions_ident(text, col))
        })
        .map(|(label, _)| label)
        .collect()
}

/// Check whether rewriting `step_name` with `cfg` drops columns referenced by
/// downstream steps in `arcform.yaml` or saved charts/dashboards.
///
/// Pending left/right clean steps are inlined as CTEs over the existing source
/// tables before running DuckDB `DESCRIBE`, so adding key cleaning to a
/// committed join with no existing clean-step tables succeeds cleanly.
///
/// # Errors
///
/// Returns an error if DuckDB fails to describe the existing step or candidate
/// query, or if the manifest cannot be read.
pub fn check_rewrite_schema_guard(
    dir: &Path,
    step_name: &str,
    cfg: &JoinCommitConfig,
) -> Result<SchemaGuardResult, String> {
    cfg.validate()?;
    let Some(conn) = attach_read_only(dir)? else {
        return Ok(SchemaGuardResult::Ok);
    };

    let current_sql = format!("SELECT * FROM {}", quote_ident(step_name));
    let Ok(old_cols) = describe_query_columns(&conn, &current_sql) else {
        // Step has not been materialised in DuckDB yet, so there is no existing schema to break.
        return Ok(SchemaGuardResult::Ok);
    };

    let mut ctes = Vec::new();
    let left_cte = if cfg.needs_left_clean() {
        let clean_sql = clean_step_sql(GUARD_LEFT_CLEAN_CTE, &cfg.to_clean_header(CleanSide::Left));
        let select_body = extract_ctas_select(&clean_sql)?;
        ctes.push(format!(
            "{} AS ({select_body})",
            quote_ident(GUARD_LEFT_CLEAN_CTE)
        ));
        Some(GUARD_LEFT_CLEAN_CTE.to_string())
    } else {
        None
    };
    let right_cte = if cfg.needs_right_clean() {
        let clean_sql = clean_step_sql(
            GUARD_RIGHT_CLEAN_CTE,
            &cfg.to_clean_header(CleanSide::Right),
        );
        let select_body = extract_ctas_select(&clean_sql)?;
        ctes.push(format!(
            "{} AS ({select_body})",
            quote_ident(GUARD_RIGHT_CLEAN_CTE)
        ));
        Some(GUARD_RIGHT_CLEAN_CTE.to_string())
    } else {
        None
    };

    let candidate_header = cfg.to_join_header(left_cte, right_cte);
    let types_differ = key_pair_types_differ_on_conn(&conn, cfg);
    let candidate_ctas = materialised_join_sql(step_name, &candidate_header, &types_differ);
    let candidate_select = extract_ctas_select(&candidate_ctas)?;
    let candidate_query = if ctes.is_empty() {
        candidate_select
    } else {
        format!("WITH {}\n{candidate_select}", ctes.join(",\n"))
    };

    let new_cols = describe_query_columns(&conn, &candidate_query)?;
    let new_lower: BTreeSet<String> = new_cols
        .iter()
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    let removed_columns: Vec<String> = old_cols
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| !new_lower.contains(&name.to_ascii_lowercase()))
        .collect();
    if removed_columns.is_empty() {
        return Ok(SchemaGuardResult::Ok);
    }

    let manifest = load_manifest(dir)?;
    let mut affected_steps = Vec::new();
    for step in manifest.leaves() {
        if !step_reads_table(dir, step, step_name) {
            continue;
        }
        let Some(text) = step_text(dir, step) else {
            continue;
        };
        if removed_columns
            .iter()
            .any(|col| text_mentions_ident(&text, col))
        {
            affected_steps.push(step.name.clone());
        }
    }
    let affected_charts = scan_affected_charts(dir, step_name, &removed_columns);

    if affected_steps.is_empty() && affected_charts.is_empty() {
        Ok(SchemaGuardResult::Ok)
    } else {
        Ok(SchemaGuardResult::NeedsConfirmation {
            removed_columns,
            affected_steps,
            affected_charts,
        })
    }
}

struct PreparedCleanSide {
    new_step: Option<String>,
    obsolete_step: Option<String>,
}

struct CleanSideContext<'a> {
    runner: &'a Runner,
    dir: &'a Path,
    manifest: &'a arc::spec::Manifest,
    step_name: &'a str,
    cfg: &'a JoinCommitConfig,
}

fn prepare_clean_side(
    ctx: &CleanSideContext<'_>,
    taken: &mut BTreeSet<String>,
    newly_created: &mut Vec<String>,
    rewritten_existing: &mut Vec<(String, String)>,
    side: CleanSide,
    old_clean: Option<String>,
) -> Result<PreparedCleanSide, String> {
    let needed = match side {
        CleanSide::Left => ctx.cfg.needs_left_clean(),
        CleanSide::Right => ctx.cfg.needs_right_clean(),
    };
    if !needed {
        return Ok(PreparedCleanSide {
            new_step: None,
            obsolete_step: old_clean,
        });
    }

    let (table, key_col) = match side {
        CleanSide::Left => (
            ctx.cfg.left_table.as_str(),
            ctx.cfg.left_columns.first().map(String::as_str),
        ),
        CleanSide::Right => (
            ctx.cfg.right_table.as_str(),
            ctx.cfg.right_columns.first().map(String::as_str),
        ),
    };
    let clean_header = ctx.cfg.to_clean_header(side);

    if let Some(existing) = old_clean.as_deref() {
        let existing_step = ctx
            .manifest
            .leaves()
            .into_iter()
            .find(|s| s.name.eq_ignore_ascii_case(existing));
        let other_readers = step_readers_in_manifest(ctx.dir, ctx.manifest, existing)
            .into_iter()
            .any(|r| !r.eq_ignore_ascii_case(ctx.step_name));
        if let Some(step_rec) = existing_step.filter(|_| !other_readers) {
            let original_sql = step_rec
                .sql
                .as_deref()
                .and_then(|rel| std::fs::read_to_string(ctx.dir.join(rel)).ok());
            let sql = clean_step_sql(existing, &clean_header);
            rewrite_sql(ctx.runner, ctx.dir, existing, &sql)?;
            if let Some(orig) = original_sql {
                rewritten_existing.push((existing.to_string(), orig));
            }
            // top level: compares top-level indices of Brightfield-recorded clean-keys and join steps for reorder.
            let pos_clean = ctx
                .manifest
                .top_level_steps()
                .iter()
                .position(|s| s.name.eq_ignore_ascii_case(existing));
            // top level: compares top-level indices of Brightfield-recorded clean-keys and join steps for reorder.
            let pos_join = ctx
                .manifest
                .top_level_steps()
                .iter()
                .position(|s| s.name.eq_ignore_ascii_case(ctx.step_name));
            if let (Some(c), Some(j)) = (pos_clean, pos_join) {
                if c > j {
                    reorder_step_before(ctx.runner, ctx.dir, existing, ctx.step_name)?;
                }
            }
            return Ok(PreparedCleanSide {
                new_step: Some(existing.to_string()),
                obsolete_step: None,
            });
        }
    }

    let new_name = disambiguate_clean_step_name(table, key_col, taken);
    taken.insert(new_name.clone());
    let sql = clean_step_sql(&new_name, &clean_header);
    let clean_group = format!("join/{}", ctx.step_name);
    let clean_meta = pre_join_clean_metadata(&clean_group);
    record_sql_with_metadata(ctx.runner, ctx.dir, &sql, &new_name, &clean_meta)?;
    newly_created.push(new_name.clone());
    reorder_step_before(ctx.runner, ctx.dir, &new_name, ctx.step_name)?;

    Ok(PreparedCleanSide {
        new_step: Some(new_name),
        obsolete_step: old_clean,
    })
}

fn format_not_put_back(step: &str, missing: Option<&[String]>) -> String {
    match missing {
        Some(list) if !list.is_empty() => format!(
            "the Protocol changed while removing {step} and could not be restored (missing: {})",
            list.join(", ")
        ),
        _ => format!("the Protocol changed while removing {step} and could not be restored"),
    }
}

fn sync_model_after_rewrite(
    dir: &Path,
    model_opt: Option<&Model>,
    step_name: &str,
    cfg: &JoinCommitConfig,
    left_clean_step: Option<String>,
    right_clean_step: Option<String>,
) -> Result<(Option<Model>, Option<String>), String> {
    let Some(model) = model_opt else {
        return Ok((None, None));
    };

    if let Some(rel) = model.relationships.iter().find(|r| {
        r.meta
            .materialised_step
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(step_name))
    }) {
        let rel_name = rel.name.clone();
        let updated = update_model_for_materialised_join(
            model,
            &rel_name,
            step_name,
            cfg,
            left_clean_step,
            right_clean_step,
        )?;
        write_updated_model(dir, &updated)?;
        return Ok((Some(updated), Some(rel_name)));
    }

    if cfg.kind == JoinKind::Cross
        || cfg.left_columns.is_empty()
        || cfg.left_columns.len() != cfg.right_columns.len()
    {
        return Ok((Some(model.clone()), None));
    }

    let left_ds = model
        .datasets
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(&cfg.left_table))
        .map(|d| d.name.clone());
    let right_ds = model
        .datasets
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(&cfg.right_table))
        .map(|d| d.name.clone());
    let (Some(from), Some(to)) = (left_ds, right_ds) else {
        return Ok((Some(model.clone()), None));
    };

    let updated = apply(
        model,
        &Edit::SyncJoin(Box::new(JoinSync {
            from,
            to,
            from_columns: cfg.left_columns.clone(),
            to_columns: cfg.right_columns.clone(),
            join_kind: Some(cfg.kind.as_str().to_string()),
            prefix: cfg.effective_prefix(),
            materialised_step: Some(step_name.to_string()),
            left_clean_step,
            right_clean_step,
            key_cleaning: (!cfg.key_cleaning.is_empty()).then(|| cfg.key_cleaning.clone()),
        })),
    )
    .map_err(|e| e.0)?;
    let rel_name = updated
        .relationships
        .iter()
        .find(|r| {
            r.meta
                .materialised_step
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(step_name))
        })
        .map(|r| r.name.clone());
    write_updated_model(dir, &updated)?;
    Ok((Some(updated), rel_name))
}

/// Rewrite an existing committed join step in place via `arc sql rewrite`,
/// managing pre-join clean steps, pruning unshared obsolete clean steps only
/// after the join rewrite succeeds, running `arc`, and updating `model.ossie.yaml`.
///
/// # Errors
///
/// Returns an error if recording/rewriting/reordering/removing steps fails,
/// `arc` fails to run, or `model.ossie.yaml` cannot be updated.
pub fn rewrite_committed_join(
    runner: &Runner,
    dir: &Path,
    model_opt: Option<&Model>,
    step_name: &str,
    cfg: &JoinCommitConfig,
) -> Result<(Option<Model>, MaterialiseResult), String> {
    rewrite_committed_join_with_remover(runner, dir, model_opt, step_name, cfg, |name| {
        remove_step(runner, dir, name)
    })
}

/// Test hook for [`rewrite_committed_join`] with an injected obsolete-step remover.
///
/// # Errors
///
/// Returns an error if recording/rewriting/reordering/removing steps fails,
/// `arc` fails to run, or `model.ossie.yaml` cannot be updated.
#[doc(hidden)]
pub fn rewrite_committed_join_with_remover<F>(
    runner: &Runner,
    dir: &Path,
    model_opt: Option<&Model>,
    step_name: &str,
    cfg: &JoinCommitConfig,
    mut remover: F,
) -> Result<(Option<Model>, MaterialiseResult), String>
where
    F: FnMut(&str) -> Result<StepRemoval, String>,
{
    cfg.validate()?;
    let manifest = load_manifest(dir)?;
    if !manifest
        .leaves()
        .into_iter()
        .any(|s| s.name.eq_ignore_ascii_case(step_name))
    {
        return Err(format!("the Protocol has no step named {step_name}"));
    }

    let (old_left_clean, old_right_clean) =
        find_existing_clean_steps(dir, &manifest, model_opt, step_name);
    let mut taken = manifest_step_names(&manifest);
    let mut newly_created_clean = Vec::new();
    let mut rewritten_existing_clean = Vec::new();

    let clean_ctx = CleanSideContext {
        runner,
        dir,
        manifest: &manifest,
        step_name,
        cfg,
    };
    let left_prep = match prepare_clean_side(
        &clean_ctx,
        &mut taken,
        &mut newly_created_clean,
        &mut rewritten_existing_clean,
        CleanSide::Left,
        old_left_clean,
    ) {
        Ok(prep) => prep,
        Err(err) => {
            rollback_clean_changes(runner, dir, &newly_created_clean, &rewritten_existing_clean);
            return Err(err);
        }
    };
    let right_prep = match prepare_clean_side(
        &clean_ctx,
        &mut taken,
        &mut newly_created_clean,
        &mut rewritten_existing_clean,
        CleanSide::Right,
        old_right_clean,
    ) {
        Ok(prep) => prep,
        Err(err) => {
            rollback_clean_changes(runner, dir, &newly_created_clean, &rewritten_existing_clean);
            return Err(err);
        }
    };

    // Always rewrite the materialised join step FIRST so it no longer reads any
    // obsolete clean steps before we attempt to remove them.
    let join_header = cfg.to_join_header(left_prep.new_step.clone(), right_prep.new_step.clone());
    let types_differ = key_pair_types_differ(dir, cfg);
    let join_sql = materialised_join_sql(step_name, &join_header, &types_differ);
    if let Err(err) = rewrite_sql(runner, dir, step_name, &join_sql) {
        rollback_clean_changes(runner, dir, &newly_created_clean, &rewritten_existing_clean);
        return Err(err);
    }

    // Only after the join step rewrite succeeds, prune any obsolete clean steps
    // that no other step in the Protocol reads.
    let refreshed_manifest = load_manifest(dir)?;
    let mut retained_left_clean = left_prep.new_step.clone();
    let mut retained_right_clean = right_prep.new_step.clone();
    let mut removal_errors = Vec::new();

    for (is_left, obsolete) in [
        (true, left_prep.obsolete_step),
        (false, right_prep.obsolete_step),
    ] {
        let Some(old_name) = obsolete else {
            continue;
        };
        let still_read = !step_readers_in_manifest(dir, &refreshed_manifest, &old_name).is_empty();
        if still_read {
            continue;
        }
        match remover(&old_name) {
            Ok(StepRemoval::Gone | StepRemoval::Removed { .. }) => {}
            Ok(StepRemoval::NotPutBack { missing }) => {
                if is_left {
                    if retained_left_clean.is_none() {
                        retained_left_clean = Some(old_name.clone());
                    }
                } else if retained_right_clean.is_none() {
                    retained_right_clean = Some(old_name.clone());
                }
                removal_errors.push(format_not_put_back(&old_name, missing.as_deref()));
            }
            Err(err) => {
                if is_left {
                    if retained_left_clean.is_none() {
                        retained_left_clean = Some(old_name.clone());
                    }
                } else if retained_right_clean.is_none() {
                    retained_right_clean = Some(old_name.clone());
                }
                removal_errors.push(format!("could not remove {old_name}: {err}"));
            }
        }
    }

    if !removal_errors.is_empty() {
        // Keep model.ossie.yaml consistent with arcform.yaml by retaining any
        // unremoved clean step references before surfacing the refusal.
        let _ = sync_model_after_rewrite(
            dir,
            model_opt,
            step_name,
            cfg,
            retained_left_clean,
            retained_right_clean,
        );
        brightfield_protocol::HistoryStore::Arcform.refresh_latest_model(dir);
        return Err(removal_errors.join("; "));
    }

    // Sync model.ossie.yaml before running arc so the model metadata matches
    // the rewritten manifest even if `run_preview` fails.
    let (updated_model, relationship_name) = sync_model_after_rewrite(
        dir,
        model_opt,
        step_name,
        cfg,
        retained_left_clean.clone(),
        retained_right_clean.clone(),
    )?;
    // Refresh the newest recorded ProtocolState unconditionally so rewrites
    // that skip `write_updated_model` (single-source Protocols, Cross joins,
    // or joins over derived steps outside `model.datasets`) still record the
    // rewritten join SQL alongside any newly added clean step.
    brightfield_protocol::HistoryStore::Arcform.refresh_latest_model(dir);

    crate::own_files::run_preview(dir, runner)?;

    Ok((
        updated_model,
        MaterialiseResult {
            step_name: step_name.to_string(),
            left_clean_step: retained_left_clean,
            right_clean_step: retained_right_clean,
            relationship_name,
        },
    ))
}

/// Sync a committed Grid join step into `model.ossie.yaml` when the file exists
/// and both source tables belong to `model.datasets`.
///
/// Returns `Ok(true)` when `model.ossie.yaml` was updated, or `Ok(false)` when
/// sync was skipped quietly (no model file, keyless cross join, or derived step
/// outside `model.datasets`).
///
/// # Errors
///
/// Returns an error if `model.ossie.yaml` exists but cannot be read, edited, or written.
pub fn sync_grid_join_to_model(
    dir: &Path,
    step_name: &str,
    header: &BrightfieldJoinHeader,
) -> Result<bool, String> {
    let model_path = dir.join(crate::discovery::MODEL_FILE);
    if !model_path.is_file() {
        return Ok(false);
    }
    if header.kind.trim().eq_ignore_ascii_case("cross")
        || header.left_columns.is_empty()
        || header.left_columns.len() != header.right_columns.len()
    {
        return Ok(false);
    }

    let text = std::fs::read_to_string(&model_path)
        .map_err(|e| format!("{}: {e}", model_path.display()))?;
    let mut model =
        brightfield_ossie::read(&text).map_err(|e| format!("{}: {e:?}", model_path.display()))?;
    // Partition out foreign-table relationships before applying `SyncJoin`;
    // keep their names so an appended in-model relationship avoids colliding
    // with them, and `write_updated_model` preserves them verbatim on disk.
    let dataset_names: BTreeSet<String> = model.datasets.iter().map(|d| d.name.clone()).collect();
    let foreign_names: BTreeSet<String> = model
        .relationships
        .iter()
        .filter(|r| !dataset_names.contains(&r.from) || !dataset_names.contains(&r.to))
        .map(|r| r.name.clone())
        .collect();
    model
        .relationships
        .retain(|r| dataset_names.contains(&r.from) && dataset_names.contains(&r.to));
    let before_len = model.relationships.len();

    let left_ds = model
        .datasets
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(&header.left_table))
        .map(|d| d.name.clone());
    let right_ds = model
        .datasets
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(&header.right_table))
        .map(|d| d.name.clone());
    let (Some(from), Some(to)) = (left_ds, right_ds) else {
        return Ok(false);
    };

    let join_kind = match header.kind.trim().to_ascii_lowercase().as_str() {
        "" => "left".to_string(),
        other => other.to_string(),
    };
    let mut updated = apply(
        &model,
        &Edit::SyncJoin(Box::new(JoinSync {
            from,
            to,
            from_columns: header.left_columns.clone(),
            to_columns: header.right_columns.clone(),
            join_kind: Some(join_kind),
            prefix: header
                .prefix
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            materialised_step: Some(step_name.to_string()),
            left_clean_step: header.left_clean_step.clone(),
            right_clean_step: header.right_clean_step.clone(),
            key_cleaning: header.key_cleaning.clone().filter(|kc| !kc.is_empty()),
        })),
    )
    .map_err(|e| e.0)?;

    if updated.relationships.len() > before_len {
        let new_idx = updated.relationships.len() - 1;
        if foreign_names.contains(&updated.relationships[new_idx].name) {
            let mut used = foreign_names;
            for (i, rel) in updated.relationships.iter().enumerate() {
                if i != new_idx {
                    used.insert(rel.name.clone());
                }
            }
            let base = updated.relationships[new_idx].name.clone();
            updated.relationships[new_idx].name = disambiguate_relationship_name(&base, &used);
        }
    }

    write_updated_model(dir, &updated)?;
    Ok(true)
}

fn read_clean_keys_header(
    dir: &Path,
    manifest: &arc::spec::Manifest,
    step_name: &str,
) -> Option<BrightfieldCleanKeysHeader> {
    let step = manifest
        .leaves()
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(step_name))?;
    let rel = step.sql.as_deref()?;
    let sql = std::fs::read_to_string(dir.join(rel)).ok()?;
    parse_brightfield_clean_keys_header(&sql)
}

/// Read join metadata from a recorded Protocol step's SQL file in `dir`.
///
/// For unedited `arc operation record join-tables` steps whose input tables
/// point to recorded `-- brightfield-clean-keys:` steps, this unwraps those
/// clean steps to restore the original `left_table`/`right_table`,
/// `left_clean_step`/`right_clean_step`, and merged `key_cleaning`.
#[must_use]
pub fn header_from_recorded_step(dir: &Path, step_name: &str) -> Option<BrightfieldJoinHeader> {
    let manifest = arc::spec::Manifest::load(dir).ok()?;
    let step = manifest
        .leaves()
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(step_name))?;
    let rel = step.sql.as_deref()?;
    let sql = std::fs::read_to_string(dir.join(rel)).ok()?;
    let mut header = parse_join_step_metadata(&sql)?;

    let mut merged_cleaning = header.key_cleaning.clone().unwrap_or_default();
    let mut unwrapped_any = false;
    if header.left_clean_step.is_none() {
        if let Some(clean_hdr) = read_clean_keys_header(dir, &manifest, &header.left_table) {
            header.left_clean_step = Some(header.left_table.clone());
            header.left_table = clean_hdr.source_table;
            if clean_hdr.normalise.any() {
                merged_cleaning.normalise = clean_hdr.normalise;
            }
            merged_cleaning.left_mappings = clean_hdr.mappings;
            merged_cleaning.left_exclude_values = clean_hdr.exclude_values;
            merged_cleaning.left_exclude_nulls = clean_hdr.exclude_nulls;
            unwrapped_any = true;
        }
    }
    if header.right_clean_step.is_none() {
        if let Some(clean_hdr) = read_clean_keys_header(dir, &manifest, &header.right_table) {
            header.right_clean_step = Some(header.right_table.clone());
            header.right_table = clean_hdr.source_table;
            if clean_hdr.normalise.any() {
                merged_cleaning.normalise = clean_hdr.normalise;
            }
            merged_cleaning.right_mappings = clean_hdr.mappings;
            merged_cleaning.right_exclude_values = clean_hdr.exclude_values;
            merged_cleaning.right_exclude_nulls = clean_hdr.exclude_nulls;
            unwrapped_any = true;
        }
    }
    if unwrapped_any {
        header.key_cleaning = (!merged_cleaning.is_empty()).then_some(merged_cleaning);
    }
    Some(header)
}

/// Whether the recorded SQL step `step_name` in `dir` matches `rel`'s current
/// tables, keys, join kind, prefix, and key cleaning rules.
///
/// Returns `true` when the recorded step carries no parseable join metadata
/// (hand-edited SQL) or uses a custom SQL `ON` condition that the Ossie
/// relationship cannot represent, so reopening from Model view leaves
/// hand-authored SQL untouched
/// (`reopening_hand_edited_materialised_join_sql_preserves_file_untouched`).
#[must_use]
pub fn recorded_step_matches_relationship(dir: &Path, step_name: &str, rel: &Relationship) -> bool {
    let Some(recorded) = header_from_recorded_step(dir, step_name) else {
        return true;
    };
    let want = JoinCommitConfig::from_relationship(rel);
    if !recorded.left_table.eq_ignore_ascii_case(&want.left_table)
        || !recorded.right_table.eq_ignore_ascii_case(&want.right_table)
    {
        return false;
    }
    let rec_kind = JoinKind::parse(&recorded.kind).unwrap_or(JoinKind::Left);
    if rec_kind != want.kind {
        return false;
    }
    if recorded
        .condition
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
    {
        return true;
    }
    if want.kind != JoinKind::Cross {
        let cols_match = |a: &[String], b: &[String]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|(x, y)| x.eq_ignore_ascii_case(y))
        };
        if !cols_match(&recorded.left_columns, &want.left_columns)
            || !cols_match(&recorded.right_columns, &want.right_columns)
        {
            return false;
        }
    }
    let rec_prefix = recorded
        .prefix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let want_prefix_owned = want.effective_prefix();
    let want_prefix = want_prefix_owned.as_deref();
    let default_right_prefix = format!("{}_", want.right_table);
    let prefix_matches = match (rec_prefix, want_prefix) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        (Some(a), None) => a == default_right_prefix,
        (None, Some(b)) => b == default_right_prefix,
    };
    if !prefix_matches {
        return false;
    }
    let rec_clean = recorded.key_cleaning.filter(|kc| !kc.is_empty());
    let want_clean = (!want.key_cleaning.is_empty()).then_some(want.key_cleaning);
    rec_clean == want_clean
}

/// Record a Grid join step (with optional pre-join clean steps), and sync it
/// into `model.ossie.yaml` when both source tables belong to the model.
///
/// A failure while syncing `model.ossie.yaml` after `arc` has already recorded
/// the steps is reported in [`GridJoinRecordResult::sync_warning`] rather than
/// returning `Err`, so callers still mark the recorded draft complete.
///
/// # Errors
///
/// Returns an error if validation fails or `arc` refuses to record any step.
pub fn record_grid_join_with_cleaning(
    runner: &Runner,
    dir: &Path,
    step_name: &str,
    cfg: &JoinCommitConfig,
) -> Result<GridJoinRecordResult, String> {
    cfg.validate()?;
    let manifest = load_manifest(dir)?;
    let mut taken = manifest_step_names(&manifest);
    let mut created_steps = Vec::new();
    let clean_group = format!("join/{step_name}");
    let clean_meta = pre_join_clean_metadata(&clean_group);

    let left_clean_step = if cfg.needs_left_clean() {
        let name = disambiguate_clean_step_name(
            &cfg.left_table,
            cfg.left_columns.first().map(String::as_str),
            &taken,
        );
        taken.insert(name.clone());
        let sql = clean_step_sql(&name, &cfg.to_clean_header(CleanSide::Left));
        record_sql_with_metadata(runner, dir, &sql, &name, &clean_meta)?;
        created_steps.push(name.clone());
        Some(name)
    } else {
        None
    };

    let right_clean_step = if cfg.needs_right_clean() {
        let name = disambiguate_clean_step_name(
            &cfg.right_table,
            cfg.right_columns.first().map(String::as_str),
            &taken,
        );
        taken.insert(name.clone());
        let sql = clean_step_sql(&name, &cfg.to_clean_header(CleanSide::Right));
        if let Err(err) = record_sql_with_metadata(runner, dir, &sql, &name, &clean_meta) {
            rollback_steps(runner, dir, &created_steps);
            return Err(err);
        }
        created_steps.push(name.clone());
        Some(name)
    } else {
        None
    };

    if let Err(err) = record_join_step_two_tier(
        runner,
        dir,
        step_name,
        cfg,
        left_clean_step.as_deref(),
        right_clean_step.as_deref(),
    ) {
        rollback_steps(runner, dir, &created_steps);
        return Err(err);
    }

    let header = cfg.to_join_header(left_clean_step.clone(), right_clean_step.clone());
    let (model_synced, sync_warning) = match sync_grid_join_to_model(dir, step_name, &header) {
        Ok(synced) => (synced, None),
        Err(why) => (false, Some(why)),
    };
    let relationship_name = if model_synced {
        std::fs::read_to_string(dir.join(crate::discovery::MODEL_FILE))
            .ok()
            .and_then(|text| brightfield_ossie::read(&text).ok())
            .and_then(|model| {
                model
                    .relationships
                    .into_iter()
                    .find(|r| {
                        r.meta
                            .materialised_step
                            .as_deref()
                            .is_some_and(|s| s.eq_ignore_ascii_case(step_name))
                    })
                    .map(|r| r.name)
            })
    } else {
        None
    };

    Ok(GridJoinRecordResult {
        materialised: MaterialiseResult {
            step_name: step_name.to_string(),
            left_clean_step,
            right_clean_step,
            relationship_name,
        },
        model_synced,
        sync_warning,
    })
}

/// Inspect which Protocol steps and downstream readers (manifest steps and
/// saved charts/dashboards) belong to `rel_name` before dropping a materialised
/// model join.
#[must_use]
pub fn drop_model_join_plan(dir: &Path, model: &Model, rel_name: &str) -> DropJoinPlan {
    let Some(rel) = model.relationships.iter().find(|r| r.name == rel_name) else {
        return DropJoinPlan {
            materialised_step: None,
            clean_steps: Vec::new(),
            downstream_readers: Vec::new(),
        };
    };
    let Ok(manifest) = arc::spec::Manifest::load(dir) else {
        return DropJoinPlan {
            materialised_step: rel.meta.materialised_step.clone(),
            clean_steps: Vec::new(),
            downstream_readers: Vec::new(),
        };
    };

    let materialised_step = rel.meta.materialised_step.clone().filter(|step| {
        manifest
            .leaves()
            .into_iter()
            .any(|s| s.name.eq_ignore_ascii_case(step))
    });

    let mut downstream_readers = materialised_step
        .as_deref()
        .map(|step| step_downstream_readers(dir, &manifest, step))
        .unwrap_or_default();
    if materialised_step.is_some() {
        let legacy_join_dash = join_dashboard_file(dir, rel_name);
        if legacy_join_dash.is_file() {
            let label = format!(
                "chart/dashboard {}",
                relative_chart_label(dir, DASHBOARDS_DIR, &legacy_join_dash)
            );
            if !downstream_readers.contains(&label) {
                downstream_readers.push(label);
            }
        }
    }

    let mut clean_steps = Vec::new();
    let mut seen = BTreeSet::new();
    for candidate in [
        rel.meta.left_clean_step.as_deref(),
        rel.meta.right_clean_step.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if !seen.insert(candidate.to_ascii_lowercase()) {
            continue;
        }
        if !manifest
            .leaves()
            .into_iter()
            .any(|s| s.name.eq_ignore_ascii_case(candidate))
        {
            continue;
        }
        let readers = step_readers_in_manifest(dir, &manifest, candidate);
        let shared = readers.iter().any(|reader| {
            materialised_step
                .as_deref()
                .is_none_or(|mat| !reader.eq_ignore_ascii_case(mat))
        }) || !step_chart_readers(dir, candidate).is_empty();
        if !shared {
            clean_steps.push(candidate.to_string());
        }
    }

    DropJoinPlan {
        materialised_step,
        clean_steps,
        downstream_readers,
    }
}

/// Remove the materialised join step and its unshared clean steps described by
/// `plan`, refusing if downstream readers still depend on the join step.
///
/// # Errors
///
/// Returns an error if downstream readers remain or if `arc` refuses removal.
pub fn remove_materialised_join_steps(
    runner: &Runner,
    dir: &Path,
    plan: &DropJoinPlan,
) -> Result<(), String> {
    if !plan.downstream_readers.is_empty() {
        let name = plan.materialised_step.as_deref().unwrap_or("the join step");
        return Err(format!(
            "cannot remove {name} while downstream steps or charts read it: {}",
            plan.downstream_readers.join(", ")
        ));
    }
    if let Some(step) = &plan.materialised_step {
        let manifest = load_manifest(dir)?;
        let current_readers = step_downstream_readers(dir, &manifest, step);
        if !current_readers.is_empty() {
            return Err(format!(
                "cannot remove {step} while downstream steps or charts read it: {}",
                current_readers.join(", ")
            ));
        }
        match remove_step(runner, dir, step)? {
            StepRemoval::Gone | StepRemoval::Removed { .. } => {}
            StepRemoval::NotPutBack { missing } => {
                return Err(format_not_put_back(step, missing.as_deref()));
            }
        }
    }
    for clean_step in &plan.clean_steps {
        let manifest = load_manifest(dir)?;
        if !step_downstream_readers(dir, &manifest, clean_step).is_empty() {
            continue;
        }
        match remove_step(runner, dir, clean_step)? {
            StepRemoval::Gone | StepRemoval::Removed { .. } => {}
            StepRemoval::NotPutBack { missing } => {
                return Err(format_not_put_back(clean_step, missing.as_deref()));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use brightfield_ossie::{Dataset, DatasetMeta, DecidedBy, Field, FieldMeta, ModelMeta, Role};

    use super::*;

    fn make_field(name: &str) -> Field {
        Field {
            name: name.to_string(),
            expression_sql: name.to_string(),
            dialects: Vec::new(),
            dialects_only: false,
            datatype: None,
            meta: FieldMeta {
                finetype: None,
                decided_by: DecidedBy::Analyst,
                other: serde_json::Map::new(),
            },
            extras: Default::default(),
            other_extensions: Vec::new(),
        }
    }

    fn make_dataset(name: &str, cols: &[&str], role: Role) -> Dataset {
        Dataset {
            name: name.to_string(),
            description: None,
            metrics: Vec::new(),
            source: format!("{name}.csv"),
            primary_key: Vec::new(),
            fields: cols.iter().map(|c| make_field(c)).collect(),
            meta: DatasetMeta {
                role,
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
                rows: None,
                other: serde_json::Map::new(),
            },
            extras: Default::default(),
            other_extensions: Vec::new(),
        }
    }

    fn make_model_meta() -> ModelMeta {
        ModelMeta {
            generator: "test".to_string(),
            pass: None,
            typing: None,
            sample_rows: None,
            rejected: Vec::new(),
            skipped_sources: Vec::new(),
            other: serde_json::Map::new(),
        }
    }

    fn read_disk_model(dir: &Path) -> Model {
        let text = std::fs::read_to_string(dir.join(crate::discovery::MODEL_FILE))
            .expect("read model.ossie.yaml");
        brightfield_ossie::read(&text).expect("parse model.ossie.yaml")
    }

    #[test]
    fn cleaning_spec_and_ossie_conversions_roundtrip() {
        let spec = JoinCleaningSpec {
            normalise: JoinNormaliseFlags {
                trim_spaces: true,
                ignore_case: true,
                strip_accents: false,
                ignore_whitespace: true,
            },
            left_mappings: vec![JoinKeyMapping {
                column: "country".to_string(),
                from: "US".to_string(),
                to: "United States".to_string(),
            }],
            right_mappings: vec![JoinKeyMapping {
                column: "name".to_string(),
                from: "UK".to_string(),
                to: "United Kingdom".to_string(),
            }],
            left_exclude_values: BTreeMap::from([("country".to_string(), vec!["XK".to_string()])]),
            right_exclude_values: BTreeMap::new(),
            left_exclude_nulls: true,
            right_exclude_nulls: false,
        };
        let ossie = cleaning_spec_to_ossie(&spec);
        assert_eq!(ossie_to_cleaning_spec(&ossie), spec);
    }

    #[test]
    fn grid_join_sync_appends_distinct_key_pair_and_skips_derived_step() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let model = Model {
            name: "flights_proto".to_string(),
            description: None,
            metrics: Vec::new(),
            datasets: vec![
                make_dataset("flights", &["id", "origin", "dest"], Role::Event),
                make_dataset("airports", &["code", "city"], Role::Reference),
            ],
            relationships: Vec::new(),
            meta: make_model_meta(),
            extras: Default::default(),
            other_extensions: Vec::new(),
        };
        crate::discovery::write_model_file(tmp.path(), &brightfield_ossie::write(&model))
            .expect("write model");

        let origin_header = BrightfieldJoinHeader {
            left_table: "flights".to_string(),
            right_table: "airports".to_string(),
            kind: "left".to_string(),
            left_columns: vec!["origin".to_string()],
            right_columns: vec!["code".to_string()],
            condition: None,
            prefix: Some("orig_".to_string()),
            left_clean_step: None,
            right_clean_step: None,
            key_cleaning: None,
            using_layout: false,
        };
        assert_eq!(
            sync_grid_join_to_model(tmp.path(), "flights_joined_airports", &origin_header),
            Ok(true)
        );

        let dest_header = BrightfieldJoinHeader {
            left_columns: vec!["dest".to_string()],
            prefix: Some("dest_".to_string()),
            ..origin_header.clone()
        };
        assert_eq!(
            sync_grid_join_to_model(tmp.path(), "flights_joined_airports_on_dest", &dest_header),
            Ok(true)
        );

        // Derived step outside `model.datasets` skips sync quietly.
        let derived_header = BrightfieldJoinHeader {
            left_table: "flights_filtered".to_string(),
            ..origin_header.clone()
        };
        assert_eq!(
            sync_grid_join_to_model(
                tmp.path(),
                "flights_filtered_joined_airports",
                &derived_header
            ),
            Ok(false)
        );

        // Cross join skips sync quietly.
        let cross_header = BrightfieldJoinHeader {
            kind: "cross".to_string(),
            left_columns: Vec::new(),
            right_columns: Vec::new(),
            ..origin_header
        };
        assert_eq!(
            sync_grid_join_to_model(tmp.path(), "flights_cross_airports", &cross_header),
            Ok(false)
        );

        let disk = read_disk_model(tmp.path());
        assert_eq!(
            disk.relationships.len(),
            2,
            "two distinct key pairs produce two relationships: {:?}",
            disk.relationships
        );
        assert_eq!(disk.relationships[0].from_columns, vec!["origin"]);
        assert_eq!(
            disk.relationships[0].meta.materialised_step.as_deref(),
            Some("flights_joined_airports")
        );
        assert_eq!(disk.relationships[1].from_columns, vec!["dest"]);
        assert_eq!(
            disk.relationships[1].meta.materialised_step.as_deref(),
            Some("flights_joined_airports_on_dest")
        );
    }

    #[test]
    fn grid_join_sync_preserves_foreign_relationship_with_colliding_name() {
        use brightfield_ossie::{Evidence, Grade, RelationshipMeta, Verified};

        let tmp = tempfile::tempdir().expect("tempdir");
        let foreign_rel = Relationship {
            name: "flights_airports".to_string(),
            from: "flights".to_string(),
            to: "external_airports".to_string(),
            from_columns: vec!["origin".to_string()],
            to_columns: vec!["code".to_string()],
            meta: RelationshipMeta {
                grade: Grade::Likely,
                evidence: Evidence {
                    value_overlap: 1.0,
                    orphans: 0,
                    child_rows: 10,
                    child_type: Some("VARCHAR".to_string()),
                    parent_type: Some("VARCHAR".to_string()),
                    types_agree: true,
                    name_similarity: 0.5,
                    parent_duplicates: 0,
                    other: serde_json::Map::new(),
                },
                cardinality: "N:1".to_string(),
                verified: Verified::Full,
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
        };
        let model = Model {
            name: "flights_proto".to_string(),
            description: None,
            metrics: Vec::new(),
            datasets: vec![
                make_dataset("flights", &["id", "origin"], Role::Event),
                make_dataset("airports", &["code", "city"], Role::Reference),
            ],
            relationships: vec![foreign_rel],
            meta: make_model_meta(),
            extras: Default::default(),
            other_extensions: Vec::new(),
        };
        crate::discovery::write_model_file(tmp.path(), &brightfield_ossie::write(&model))
            .expect("write model");

        let header = BrightfieldJoinHeader {
            left_table: "flights".to_string(),
            right_table: "airports".to_string(),
            kind: "left".to_string(),
            left_columns: vec!["origin".to_string()],
            right_columns: vec!["code".to_string()],
            condition: None,
            prefix: None,
            left_clean_step: None,
            right_clean_step: None,
            key_cleaning: None,
            using_layout: false,
        };
        assert_eq!(
            sync_grid_join_to_model(tmp.path(), "flights_joined_airports", &header),
            Ok(true)
        );

        let disk = read_disk_model(tmp.path());
        assert_eq!(
            disk.relationships.len(),
            2,
            "foreign relationship with colliding name must not be dropped: {:?}",
            disk.relationships
        );
        assert!(
            disk.relationships
                .iter()
                .any(|r| r.to == "external_airports" && r.name == "flights_airports"),
            "kept foreign relationship must retain its name: {:?}",
            disk.relationships
        );
        assert!(
            disk.relationships
                .iter()
                .any(|r| r.to == "airports" && r.name == "flights_airports_2"),
            "appended synced relationship must disambiguate around foreign name: {:?}",
            disk.relationships
        );
    }
}

//! Join Profile workbench host for Model view and Grid view: async profile and
//! read-only diagnostic sub-grid coordination, bidirectional sync with Grid
//! `join-tables` drafts and committed join steps, ephemeral surviving-output
//! slices, inline schema-guard / drop confirmation bars, and Spine warning marks.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use brightfield_engine::join_profile::{
    normalised_key_expr, surviving_slice_predicate, tab_mode, JoinClause, JoinCleaningSpec,
    JoinGridTab, JoinKeyMapping, JoinKind, JoinProfile, JoinProfileRequest, TabMode,
};
use brightfield_ossie::{apply, DecidedBy, Edit, Grade, JoinMetaUpdate, Relationship};
use brightfield_protocol::graph::StepId;
use brightfield_render::model_scene::Selection;
use brightfield_workbench::chrome;
use meridian_design::{radius, scales, semantic, spacing};
use meridian_egui::{Severity, Toast};

use crate::data_grid::{ColumnWidths, GridPage, HeaderStyle, PreviewRows, TableOptions};
use crate::design::Mode;
use crate::join_profile_ui::{
    draw_collapsed_strip, draw_join_grid_tabs, draw_workbench, BarSlice, JoinGridTabsDrawn,
    JoinWorkbenchAction, JoinWorkbenchDrawn, JoinWorkbenchMode, JoinWorkbenchState, KeyFilter,
    COLLAPSED_STRIP_HEIGHT,
};
use crate::join_profile_worker::{
    join_profile_warning_mark, JoinProfileCacheKey, JoinProfileEvent, JoinProfileWorker,
    SubGridCacheKey,
};
use crate::join_sql::{
    clean_step_sql, materialised_join_sql, BrightfieldCleanKeysHeader, BrightfieldJoinHeader,
    CleanSide,
};
use crate::join_sync::{
    check_rewrite_schema_guard, cleaning_spec_to_ossie, drop_model_join_plan,
    header_from_recorded_step, ossie_to_cleaning_spec, remove_materialised_join_steps,
    rewrite_committed_join, DropJoinPlan, JoinCommitConfig, SchemaGuardResult,
};
use crate::model_inspector::ModelAction;
use crate::operation_ui::reads::JoinDraftRead;
use crate::protocol::NodeView;

use super::{CanvasHolds, MeridianApp};

/// Maximum rows requested for a read-only diagnostic sub-grid page.
const SUBGRID_ROW_LIMIT: u64 = 1_000;

/// Synthetic CTE names used when evaluating live cleaned join previews during
/// Grid `join-tables` draft authoring.
const PREVIEW_LEFT_CLEAN_CTE: &str = "__bf_draft_left_clean";
const PREVIEW_RIGHT_CLEAN_CTE: &str = "__bf_draft_right_clean";

/// Identity of the join currently bound to the workbench host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum JoinWorkbenchContextKey {
    ModelEdge {
        dir: PathBuf,
        relationship: String,
    },
    GridDraft {
        left_table: String,
        right_table: String,
    },
    GridCommitted {
        dir: PathBuf,
        step_name: String,
    },
}

/// Deferred schema-breaking rewrite waiting for explicit analyst confirmation
/// when reopening a stale materialised join from Model view.
#[derive(Debug, Clone)]
pub(super) struct PendingModelRewrite {
    pub(super) rel_name: String,
    pub(super) step_name: String,
    pub(super) cfg: JoinCommitConfig,
    pub(super) warning: String,
}

/// Deferred Model-view Drop confirmation for a relationship backed by a
/// materialised Protocol step.
#[derive(Debug, Clone)]
pub(super) struct PendingDropConfirm {
    pub(super) rel_name: String,
    pub(super) plan: DropJoinPlan,
}

/// Action returned by the inline Model-view drop confirmation bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DropConfirmChoice {
    DropRelationshipOnly,
    DropRelationshipAndStep,
    Cancel,
}

/// Inputs and outputs for drawing the top-docked Join Profile workbench, tab
/// strip, and optional read-only diagnostic sub-grid inside the Grid pane.
pub(super) struct GridJoinOverlay<'a> {
    pub(super) state: &'a mut JoinWorkbenchState,
    pub(super) mode_ctx: &'a JoinWorkbenchMode,
    pub(super) left_cols: &'a [String],
    pub(super) right_cols: &'a [String],
    pub(super) subgrid_page: Option<&'a GridPage>,
    pub(super) subgrid_loading: bool,
    pub(super) subgrid_error: Option<&'a str>,
    pub(super) actions: Vec<JoinWorkbenchAction>,
    pub(super) workbench_drawn: Option<JoinWorkbenchDrawn>,
    pub(super) tabs_drawn: Option<JoinGridTabsDrawn>,
}

/// Cached manifest scan of committed join steps for background Spine profiling.
struct SpineManifestScan {
    dir: PathBuf,
    mtime: Option<SystemTime>,
    len: Option<u64>,
    joins: Vec<(String, BrightfieldJoinHeader)>,
}

/// Cached manifest lookup for the focused Grid step's committed join header.
struct CommittedJoinCache {
    dir: PathBuf,
    step_name: String,
    mtime: Option<SystemTime>,
    len: Option<u64>,
    header: Option<BrightfieldJoinHeader>,
}

/// Cache key for read-only DuckDB table column lookups on the UI thread.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct TableColumnsCacheKey {
    dir: PathBuf,
    table_lower: String,
    db_mtime: Option<SystemTime>,
    db_len: Option<u64>,
}

/// Per-window host state for the Join Profile workbench, async worker,
/// diagnostic sub-grid pages, and Spine warning marks.
#[derive(Default)]
pub(super) struct JoinWorkbenchHost {
    pub(super) worker: JoinProfileWorker,
    pub(super) state: Option<JoinWorkbenchState>,
    pub(super) mode: Option<JoinWorkbenchMode>,
    pub(super) context_key: Option<JoinWorkbenchContextKey>,
    pub(super) committed_initial_cfg: Option<JoinCommitConfig>,
    pub(super) default_collapse_applied: bool,
    pub(super) collapsed_overrides: BTreeMap<(PathBuf, String), bool>,
    pub(super) pending_model_rewrite: Option<PendingModelRewrite>,
    pub(super) pending_drop_confirm: Option<PendingDropConfirm>,
    pub(super) pending_deduplicate_table: Option<String>,
    pub(super) subgrid_page: Option<GridPage>,
    pub(super) subgrid_loading: bool,
    pub(super) subgrid_error: Option<String>,
    pub(super) subgrid_last_key: Option<SubGridCacheKey>,
    pub(super) profile_last_key: Option<JoinProfileCacheKey>,
    pub(super) drawn: Option<JoinWorkbenchDrawn>,
    pub(super) tabs_drawn: Option<JoinGridTabsDrawn>,
    committed_join_cache: Option<CommittedJoinCache>,
    table_columns_cache: BTreeMap<TableColumnsCacheKey, Vec<String>>,
    spine_manifest_cache: Option<SpineManifestScan>,
    pub(super) spine_warnings: BTreeMap<(PathBuf, String), String>,
}

impl JoinWorkbenchHost {
    /// Clear per-frame telemetry at the head of [`MeridianApp::draw`].
    pub(super) fn begin_frame(&mut self) {
        self.drawn = None;
        self.tabs_drawn = None;
    }

    /// Reset transient workbench, sub-grid, and confirmation state when the
    /// open document changes. Remembered per-step collapsed overrides stay
    /// keyed by `(dir, step_name)` across reloads and reopens.
    pub(super) fn reset_for_document_change(&mut self, clear_cache: bool) {
        self.state = None;
        self.mode = None;
        self.context_key = None;
        self.committed_initial_cfg = None;
        self.default_collapse_applied = false;
        self.pending_model_rewrite = None;
        self.pending_drop_confirm = None;
        self.pending_deduplicate_table = None;
        self.subgrid_page = None;
        self.subgrid_loading = false;
        self.subgrid_error = None;
        self.subgrid_last_key = None;
        self.profile_last_key = None;
        self.drawn = None;
        self.tabs_drawn = None;
        self.committed_join_cache = None;
        if clear_cache {
            self.worker.clear_cache();
            self.table_columns_cache.clear();
            self.spine_manifest_cache = None;
            self.spine_warnings.clear();
        }
    }

    /// Clear Grid-bound workbench state while preserving Model-view state.
    pub(super) fn clear_grid_state(&mut self) {
        if matches!(
            self.context_key,
            Some(
                JoinWorkbenchContextKey::GridDraft { .. }
                    | JoinWorkbenchContextKey::GridCommitted { .. }
            )
        ) {
            self.state = None;
            self.mode = None;
            self.context_key = None;
            self.committed_initial_cfg = None;
            self.default_collapse_applied = false;
            self.subgrid_page = None;
            self.subgrid_loading = false;
            self.subgrid_error = None;
            self.subgrid_last_key = None;
            self.profile_last_key = None;
        }
    }

    /// Clear Model-edge workbench state while preserving Grid state.
    pub(super) fn clear_model_state(&mut self) {
        if matches!(
            self.context_key,
            Some(JoinWorkbenchContextKey::ModelEdge { .. })
        ) {
            self.state = None;
            self.mode = None;
            self.context_key = None;
            self.pending_drop_confirm = None;
            self.profile_last_key = None;
        }
    }

    /// Return the Spine warning map for `dir`, keyed by step name.
    pub(super) fn spine_warnings_for_dir(&self, dir: &Path) -> BTreeMap<StepId, String> {
        let mut out = BTreeMap::new();
        for ((d, step), msg) in &self.spine_warnings {
            if d == dir {
                out.insert(step.clone(), msg.clone());
            }
        }
        out
    }

    /// Invalidate cached profiles and manifest scan for `dir`.
    pub(super) fn invalidate_dir(&mut self, dir: &Path) {
        self.worker.invalidate_dir(dir);
        if self
            .spine_manifest_cache
            .as_ref()
            .is_some_and(|scan| scan.dir == dir)
        {
            self.spine_manifest_cache = None;
        }
        self.spine_warnings.retain(|(d, _), _| d != dir);
        self.table_columns_cache.retain(|k, _| k.dir != dir);
        if self
            .committed_join_cache
            .as_ref()
            .is_some_and(|c| c.dir == dir)
        {
            self.committed_join_cache = None;
        }
        self.profile_last_key = None;
        self.subgrid_last_key = None;
    }
}

/// Quote a SQL identifier safely for DuckDB.
fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Escape a SQL single-quoted string literal safely for DuckDB.
fn quote_sql_str(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Whether `profile` carries any unresolved quality warning (row
/// multiplication or unmatched keys on the side(s) inspected for `kind`).
///
/// Mirrors [`join_profile_warning_mark`]: on `Cross` and `Anti` joins,
/// unmatched rows are expected rather than a warning, so only fan-out flags
/// them (`profile_has_any_warning_does_not_flag_clean_anti_or_cross_joins`).
fn profile_has_any_warning(profile: &JoinProfile, kind: JoinKind) -> bool {
    if profile.has_fanout_warning(kind) {
        return true;
    }
    match kind {
        JoinKind::Cross | JoinKind::Anti => false,
        JoinKind::Right => profile.right_unmatched_rows > 0,
        JoinKind::Full => profile.left_unmatched_rows > 0 || profile.right_unmatched_rows > 0,
        JoinKind::Left | JoinKind::Inner | JoinKind::Semi => profile.left_unmatched_rows > 0,
    }
}

/// Format a human-readable schema-guard warning banner naming dropped columns
/// and affected downstream steps or charts.
pub(super) fn format_schema_guard_warning(
    removed_columns: &[String],
    affected_steps: &[String],
    affected_charts: &[String],
) -> String {
    let cols = if removed_columns.is_empty() {
        "columns".to_string()
    } else {
        removed_columns.join(", ")
    };
    let mut parts = Vec::new();
    if !affected_steps.is_empty() {
        parts.push(format!("steps: {}", affected_steps.join(", ")));
    }
    if !affected_charts.is_empty() {
        parts.push(format!("charts: {}", affected_charts.join(", ")));
    }
    let refs = if parts.is_empty() {
        "downstream assets".to_string()
    } else {
        parts.join("; ")
    };
    format!("Rewriting this join removes {cols}, referenced by {refs}.")
}

/// Build an engine [`JoinProfileRequest`] from workbench state.
pub(super) fn build_profile_request(state: &JoinWorkbenchState) -> JoinProfileRequest {
    JoinProfileRequest {
        left_table: state.left_table.clone(),
        right_table: state.right_table.clone(),
        kind: state.kind,
        clauses: state.clauses.clone(),
        custom_condition: state
            .advanced_condition
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        cleaning: if state.kind == JoinKind::Cross {
            JoinCleaningSpec::default()
        } else {
            state.cleaning.clone()
        },
        top_limit: 100,
    }
}

/// Build an engine [`JoinProfileRequest`] from a parsed [`BrightfieldJoinHeader`].
fn profile_request_from_header(header: &BrightfieldJoinHeader) -> JoinProfileRequest {
    let kind = JoinKind::parse(&header.kind).unwrap_or(JoinKind::Left);
    let clauses = header
        .left_columns
        .iter()
        .zip(&header.right_columns)
        .map(|(l, r)| JoinClause {
            left_column: l.clone(),
            right_column: r.clone(),
        })
        .collect();
    JoinProfileRequest {
        left_table: header.left_table.clone(),
        right_table: header.right_table.clone(),
        kind,
        clauses,
        custom_condition: header
            .condition
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        cleaning: header
            .key_cleaning
            .as_ref()
            .map(ossie_to_cleaning_spec)
            .unwrap_or_default(),
        top_limit: 100,
    }
}

/// Build a [`JoinCommitConfig`] from workbench state.
pub(super) fn build_commit_config(
    state: &JoinWorkbenchState,
    step_name: Option<String>,
) -> JoinCommitConfig {
    let is_cross = state.kind == JoinKind::Cross;
    JoinCommitConfig {
        left_table: state.left_table.clone(),
        right_table: state.right_table.clone(),
        kind: state.kind,
        left_columns: if is_cross {
            Vec::new()
        } else {
            state
                .clauses
                .iter()
                .map(|c| c.left_column.clone())
                .collect()
        },
        right_columns: if is_cross {
            Vec::new()
        } else {
            state
                .clauses
                .iter()
                .map(|c| c.right_column.clone())
                .collect()
        },
        condition: if is_cross {
            None
        } else {
            state
                .advanced_condition
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        },
        prefix: if state.kind.includes_right_columns() {
            let trimmed = state.prefix.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        } else {
            None
        },
        key_cleaning: if is_cross {
            brightfield_ossie::KeyCleaning::default()
        } else {
            cleaning_spec_to_ossie(&state.cleaning)
        },
        step_name,
    }
}

/// Build a [`JoinWorkbenchState`] from an Ossie [`Relationship`].
fn workbench_state_from_relationship(rel: &Relationship) -> JoinWorkbenchState {
    let kind = rel
        .meta
        .join_kind
        .as_deref()
        .and_then(JoinKind::parse)
        .unwrap_or(JoinKind::Left);
    let clauses = rel
        .from_columns
        .iter()
        .zip(&rel.to_columns)
        .map(|(l, r)| JoinClause {
            left_column: l.clone(),
            right_column: r.clone(),
        })
        .collect();
    let mut state = JoinWorkbenchState::new(rel.from.clone(), rel.to.clone(), kind, clauses);
    state.prefix = rel.meta.prefix.clone().unwrap_or_default();
    state.cleaning = rel
        .meta
        .key_cleaning
        .as_ref()
        .map(ossie_to_cleaning_spec)
        .unwrap_or_default();
    state.expanded = true;
    state
}

/// Build a [`JoinWorkbenchState`] from a parsed [`BrightfieldJoinHeader`].
fn workbench_state_from_header(header: &BrightfieldJoinHeader) -> JoinWorkbenchState {
    let kind = JoinKind::parse(&header.kind).unwrap_or(JoinKind::Left);
    let clauses = header
        .left_columns
        .iter()
        .zip(&header.right_columns)
        .map(|(l, r)| JoinClause {
            left_column: l.clone(),
            right_column: r.clone(),
        })
        .collect();
    let mut state = JoinWorkbenchState::new(
        header.left_table.clone(),
        header.right_table.clone(),
        kind,
        clauses,
    );
    state.advanced_condition = header
        .condition
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    state.show_advanced_condition = state.advanced_condition.is_some();
    state.prefix = header.prefix.clone().unwrap_or_default();
    state.cleaning = header
        .key_cleaning
        .as_ref()
        .map(ossie_to_cleaning_spec)
        .unwrap_or_default();
    state
}

/// Parse simple `left.col = right.col [AND ...]` equality clauses out of a
/// `join-tables` draft's `using` or `condition` field.
fn parse_clauses_from_draft(
    draft: &crate::operation_ui::Draft,
    left_table: &str,
    right_table: &str,
) -> (Vec<JoinClause>, Option<String>) {
    if let Some(using) = draft
        .value("using")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let clauses: Vec<JoinClause> = using
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|col| {
                let clean = col.trim_matches('"').to_string();
                JoinClause {
                    left_column: clean.clone(),
                    right_column: clean,
                }
            })
            .collect();
        if !clauses.is_empty() {
            return (clauses, None);
        }
    }
    if let Some(cond) = draft
        .value("condition")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let Some(parts) = crate::join_sql::split_top_level_and(cond) else {
            return (Vec::new(), Some(cond.to_string()));
        };
        let mut clauses = Vec::new();
        let mut all_simple = true;
        for part in parts {
            let trimmed = part.trim();
            let Some((lhs, rhs)) = trimmed.split_once('=') else {
                all_simple = false;
                break;
            };
            if lhs.contains('!')
                || lhs.contains('<')
                || lhs.contains('>')
                || lhs.contains('\'')
                || rhs.contains('=')
                || rhs.contains('\'')
                || rhs.contains('(')
                || lhs.contains('(')
            {
                all_simple = false;
                break;
            }
            let Some((lt, lc)) = split_table_col(lhs.trim()) else {
                all_simple = false;
                break;
            };
            let Some((rt, rc)) = split_table_col(rhs.trim()) else {
                all_simple = false;
                break;
            };
            if lt.eq_ignore_ascii_case(left_table) && rt.eq_ignore_ascii_case(right_table) {
                clauses.push(JoinClause {
                    left_column: lc,
                    right_column: rc,
                });
            } else if lt.eq_ignore_ascii_case(right_table) && rt.eq_ignore_ascii_case(left_table) {
                clauses.push(JoinClause {
                    left_column: rc,
                    right_column: lc,
                });
            } else {
                all_simple = false;
                break;
            }
        }
        if all_simple && !clauses.is_empty() {
            return (clauses, None);
        }
        return (Vec::new(), Some(cond.to_string()));
    }
    (Vec::new(), None)
}

fn split_table_col(expr: &str) -> Option<(String, String)> {
    let (tbl, col) = expr.split_once('.')?;
    let t = tbl.trim().trim_matches('"').trim();
    let c = col.trim().trim_matches('"').trim();
    if t.is_empty() || c.is_empty() {
        return None;
    }
    Some((t.to_string(), c.to_string()))
}

/// Build a [`JoinWorkbenchState`] from an active Grid `join-tables` [`crate::app::Making`].
fn workbench_state_from_making(making: &crate::app::Making) -> JoinWorkbenchState {
    let left_table = making.draft.on.clone().unwrap_or_default();
    let right_table = making
        .draft
        .reads
        .first()
        .map(|(_, t)| t.clone())
        .unwrap_or_default();
    let kind = making
        .draft
        .value("kind")
        .and_then(JoinKind::parse)
        .unwrap_or(JoinKind::Left);
    let (clauses, advanced_condition) =
        parse_clauses_from_draft(&making.draft, &left_table, &right_table);
    let mut state = JoinWorkbenchState::new(left_table, right_table, kind, clauses);
    state.advanced_condition = advanced_condition;
    state.show_advanced_condition = state.advanced_condition.is_some();
    state.prefix = making
        .draft
        .value("prefix")
        .map(str::to_string)
        .unwrap_or_default();
    state.expanded = true;
    state
}

/// Push workbench state edits (`kind`, `clauses` / `advanced_condition`,
/// `prefix`) back into a Grid `join-tables` [`crate::operation_ui::Draft`].
fn sync_state_into_making_draft(
    state: &JoinWorkbenchState,
    draft: &mut crate::operation_ui::Draft,
) {
    draft.set("kind", state.kind.as_str().to_string());
    if state.kind == JoinKind::Cross {
        draft.set("using", String::new());
        draft.set("condition", String::new());
    } else if let Some(cond) = state
        .advanced_condition
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        draft.set("using", String::new());
        draft.set("condition", cond.to_string());
    } else if !state.clauses.is_empty() {
        let same_names = state
            .clauses
            .iter()
            .all(|c| c.left_column.eq_ignore_ascii_case(&c.right_column));
        if same_names {
            let using = state
                .clauses
                .iter()
                .map(|c| c.left_column.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            draft.set("using", using);
            draft.set("condition", String::new());
        } else {
            let cond = state
                .clauses
                .iter()
                .map(|c| {
                    format!(
                        "{}.{} = {}.{}",
                        quote_ident(&state.left_table),
                        quote_ident(&c.left_column),
                        quote_ident(&state.right_table),
                        quote_ident(&c.right_column),
                    )
                })
                .collect::<Vec<_>>()
                .join(" AND ");
            draft.set("using", String::new());
            draft.set("condition", cond);
        }
    } else {
        draft.set("using", String::new());
        draft.set("condition", String::new());
    }
    if state.kind.includes_right_columns() {
        draft.set("prefix", state.prefix.trim().to_string());
    } else {
        draft.set("prefix", String::new());
    }
}

/// Build an optional cleaned-join preview SQL override (prelude + `CREATE OR
/// REPLACE TABLE <step> AS ...`) for live Grid `join-tables` draft preview when
/// inline key cleaning or normalisation is active.
fn build_draft_cleaned_override(
    step_name: &str,
    state: &JoinWorkbenchState,
) -> Option<(Option<String>, String)> {
    if state.kind == JoinKind::Cross || state.cleaning.is_empty() {
        return None;
    }
    let cfg = build_commit_config(state, Some(step_name.to_string()));
    let needs_left = cfg.key_cleaning.needs_left_clean();
    let needs_right = cfg.key_cleaning.needs_right_clean();
    let mut prelude_parts = Vec::new();
    let left_clean = if needs_left {
        let hdr = BrightfieldCleanKeysHeader {
            source_table: cfg.left_table.clone(),
            side: CleanSide::Left,
            key_columns: cfg.left_columns.clone(),
            normalise: cfg.key_cleaning.normalise,
            mappings: cfg.key_cleaning.left_mappings.clone(),
            exclude_values: cfg.key_cleaning.left_exclude_values.clone(),
            exclude_nulls: cfg.key_cleaning.left_exclude_nulls,
        };
        prelude_parts.push(clean_step_sql(PREVIEW_LEFT_CLEAN_CTE, &hdr));
        Some(PREVIEW_LEFT_CLEAN_CTE.to_string())
    } else {
        None
    };
    let right_clean = if needs_right {
        let hdr = BrightfieldCleanKeysHeader {
            source_table: cfg.right_table.clone(),
            side: CleanSide::Right,
            key_columns: cfg.right_columns.clone(),
            normalise: cfg.key_cleaning.normalise,
            mappings: cfg.key_cleaning.right_mappings.clone(),
            exclude_values: cfg.key_cleaning.right_exclude_values.clone(),
            exclude_nulls: cfg.key_cleaning.right_exclude_nulls,
        };
        prelude_parts.push(clean_step_sql(PREVIEW_RIGHT_CLEAN_CTE, &hdr));
        Some(PREVIEW_RIGHT_CLEAN_CTE.to_string())
    } else {
        None
    };
    let using_layout = cfg.condition.is_none()
        && !cfg.left_columns.is_empty()
        && cfg.left_columns.len() == cfg.right_columns.len()
        && cfg
            .left_columns
            .iter()
            .zip(&cfg.right_columns)
            .all(|(l, r)| l.eq_ignore_ascii_case(r));
    let header = BrightfieldJoinHeader {
        left_table: cfg.left_table.clone(),
        right_table: cfg.right_table.clone(),
        kind: cfg.kind.as_str().to_string(),
        left_columns: cfg.left_columns.clone(),
        right_columns: cfg.right_columns.clone(),
        condition: cfg.condition.clone(),
        prefix: cfg.prefix.clone(),
        left_clean_step: left_clean,
        right_clean_step: right_clean,
        key_cleaning: Some(cfg.key_cleaning),
        using_layout,
    };
    let join_sql = materialised_join_sql(step_name, &header, &[]);
    let prelude = (!prelude_parts.is_empty()).then(|| prelude_parts.join("\n"));
    Some((prelude, join_sql))
}

/// Apply an in-memory edit action to [`JoinWorkbenchState`].
///
/// Note that [`draw_workbench`] updates the corresponding field of `state` in
/// place before emitting edit actions, so this function applies each edit
/// idempotently and returns `true` for definition-changing actions so the
/// host re-syncs the draft, persists model edits, and re-profiles.
fn apply_state_edit_action(state: &mut JoinWorkbenchState, action: &JoinWorkbenchAction) -> bool {
    match action {
        JoinWorkbenchAction::SetKind(kind) => {
            state.kind = *kind;
            if tab_mode(state.kind, state.active_tab) == TabMode::Hidden {
                state.active_tab = JoinGridTab::All;
            }
            state.bar_filter = None;
            state.key_filter = None;
            true
        }
        JoinWorkbenchAction::SetClauses(clauses) => {
            state.clauses = clauses.clone();
            state.advanced_condition = None;
            state.bar_filter = None;
            state.key_filter = None;
            true
        }
        JoinWorkbenchAction::SetAdvancedCondition(cond) => {
            let norm = cond
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            state.advanced_condition = norm;
            state.bar_filter = None;
            state.key_filter = None;
            true
        }
        JoinWorkbenchAction::SetPrefix(prefix) => {
            state.prefix = prefix.clone();
            true
        }
        JoinWorkbenchAction::SetNormalise(flags) => {
            state.cleaning.normalise = *flags;
            state.bar_filter = None;
            state.key_filter = None;
            true
        }
        JoinWorkbenchAction::AddMapping { side, mapping } => {
            let list = match side {
                CleanSide::Left => &mut state.cleaning.left_mappings,
                CleanSide::Right => &mut state.cleaning.right_mappings,
            };
            list.retain(|m| {
                !(m.column.eq_ignore_ascii_case(&mapping.column) && m.from == mapping.from)
            });
            list.push(JoinKeyMapping {
                column: mapping.column.clone(),
                from: mapping.from.clone(),
                to: mapping.to.clone(),
            });
            state.bar_filter = None;
            state.key_filter = None;
            true
        }
        JoinWorkbenchAction::RemoveMapping { side, column, from } => {
            let list = match side {
                CleanSide::Left => &mut state.cleaning.left_mappings,
                CleanSide::Right => &mut state.cleaning.right_mappings,
            };
            list.retain(|m| !(m.column.eq_ignore_ascii_case(column) && m.from == *from));
            state.bar_filter = None;
            state.key_filter = None;
            true
        }
        JoinWorkbenchAction::ExcludeValue {
            side,
            column,
            value,
        } => {
            let map = match side {
                CleanSide::Left => &mut state.cleaning.left_exclude_values,
                CleanSide::Right => &mut state.cleaning.right_exclude_values,
            };
            let entry = map.entry(column.clone()).or_default();
            if !entry.iter().any(|v| v == value) {
                entry.push(value.clone());
            }
            state.bar_filter = None;
            state.key_filter = None;
            true
        }
        JoinWorkbenchAction::RemoveExcludedValue {
            side,
            column,
            value,
        } => {
            let map = match side {
                CleanSide::Left => &mut state.cleaning.left_exclude_values,
                CleanSide::Right => &mut state.cleaning.right_exclude_values,
            };
            if let Some(list) = map.get_mut(column) {
                list.retain(|v| v != value);
                if list.is_empty() {
                    map.remove(column);
                }
            }
            state.bar_filter = None;
            state.key_filter = None;
            true
        }
        JoinWorkbenchAction::SetExcludeNulls { side, exclude } => {
            match side {
                CleanSide::Left => state.cleaning.left_exclude_nulls = *exclude,
                CleanSide::Right => state.cleaning.right_exclude_nulls = *exclude,
            }
            state.bar_filter = None;
            state.key_filter = None;
            true
        }
        JoinWorkbenchAction::UndoAllCleaning => {
            state.cleaning = JoinCleaningSpec::default();
            state.bar_filter = None;
            state.key_filter = None;
            true
        }
        _ => false,
    }
}

/// Resolve output probe columns on the left and right sides of a join output
/// table for [`surviving_slice_predicate`].
fn resolve_probe_columns(
    state: &JoinWorkbenchState,
    output_cols: &[String],
    left_source_cols: &[String],
    right_source_cols: &[String],
) -> (Vec<String>, Vec<String>) {
    let find_out = |name: &str| -> Option<String> {
        output_cols
            .iter()
            .find(|c| c.eq_ignore_ascii_case(name))
            .cloned()
    };
    let left_set: BTreeSet<String> = left_source_cols
        .iter()
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let right_set: BTreeSet<String> = right_source_cols
        .iter()
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let using_keys: BTreeSet<String> = if state.advanced_condition.is_none()
        && !state.clauses.is_empty()
        && state
            .clauses
            .iter()
            .all(|c| c.left_column.eq_ignore_ascii_case(&c.right_column))
    {
        state
            .clauses
            .iter()
            .map(|c| c.left_column.to_ascii_lowercase())
            .collect()
    } else {
        BTreeSet::new()
    };

    let mut right_prefixes: Vec<String> = Vec::new();
    let trimmed_prefix = state.prefix.trim();
    if !trimmed_prefix.is_empty() {
        right_prefixes.push(trimmed_prefix.to_string());
    }
    right_prefixes.push(format!("{}_", state.right_table));

    let mut right_probes = Vec::new();
    for rc in right_source_cols {
        if using_keys.contains(&rc.to_ascii_lowercase()) {
            continue;
        }
        for pfx in &right_prefixes {
            if let Some(found) = find_out(&format!("{pfx}{rc}")) {
                if !right_probes.contains(&found) {
                    right_probes.push(found);
                }
            }
        }
        if !left_set.contains(&rc.to_ascii_lowercase()) {
            if let Some(found) = find_out(rc) {
                if !right_probes.contains(&found) {
                    right_probes.push(found);
                }
            }
        }
    }
    if right_probes.is_empty() {
        for c in &state.clauses {
            if using_keys.contains(&c.right_column.to_ascii_lowercase()) {
                continue;
            }
            for pfx in &right_prefixes {
                if let Some(found) = find_out(&format!("{pfx}{}", c.right_column)) {
                    if !right_probes.contains(&found) {
                        right_probes.push(found);
                    }
                }
            }
            if let Some(found) = find_out(&c.right_column) {
                if !right_probes.contains(&found) {
                    right_probes.push(found);
                }
            }
        }
    }
    if right_probes.is_empty() {
        for col in output_cols {
            if right_prefixes.iter().any(|pfx| {
                col.to_ascii_lowercase()
                    .starts_with(&pfx.to_ascii_lowercase())
            }) {
                right_probes.push(col.clone());
            }
        }
    }

    let mut left_probes = Vec::new();
    for lc in left_source_cols {
        if using_keys.contains(&lc.to_ascii_lowercase()) {
            continue;
        }
        if !right_set.contains(&lc.to_ascii_lowercase()) {
            if let Some(found) = find_out(lc) {
                if !left_probes.contains(&found) {
                    left_probes.push(found);
                }
            }
        }
    }
    if left_probes.is_empty() {
        for lc in left_source_cols {
            if let Some(found) = find_out(lc) {
                if !right_probes.contains(&found) && !left_probes.contains(&found) {
                    left_probes.push(found);
                }
            }
        }
    }
    if left_probes.is_empty() {
        for c in &state.clauses {
            if let Some(found) = find_out(&c.left_column) {
                if !left_probes.contains(&found) {
                    left_probes.push(found);
                }
            }
        }
    }
    (left_probes, right_probes)
}

const fn bar_slice_to_tab(slice: BarSlice) -> JoinGridTab {
    match slice {
        BarSlice::LeftIncluded | BarSlice::RightIncluded => JoinGridTab::Matched,
        BarSlice::LeftExcluded => JoinGridTab::LeftUnmatched,
        BarSlice::RightExcluded => JoinGridTab::RightUnmatched,
    }
}

const fn subgrid_source_side(kind: JoinKind, tab: JoinGridTab) -> Option<CleanSide> {
    match tab {
        JoinGridTab::Matched | JoinGridTab::LeftUnmatched => Some(CleanSide::Left),
        JoinGridTab::RightUnmatched => Some(CleanSide::Right),
        JoinGridTab::DuplicateKeys => match kind {
            JoinKind::Right => Some(CleanSide::Left),
            _ => Some(CleanSide::Right),
        },
        JoinGridTab::All => None,
    }
}

/// Apply a summary bar click to `state`, returning `true` when any read-only
/// sub-grid cache needs to be reset
/// (`bar_slice_routes_readonly_tabs_across_both_on_and_using_layouts`).
fn apply_bar_filter_toggle(state: &mut JoinWorkbenchState, slice: Option<BarSlice>) -> bool {
    match slice {
        Some(bar_slice) => {
            let mapped = bar_slice_to_tab(bar_slice);
            match state.effective_tab_mode(mapped) {
                TabMode::ReadOnlySubGrid => {
                    state.bar_filter = Some(bar_slice);
                    state.active_tab = mapped;
                    true
                }
                TabMode::SurvivingSlice => {
                    state.bar_filter = Some(bar_slice);
                    if state.effective_tab_mode(state.active_tab) == TabMode::ReadOnlySubGrid {
                        state.active_tab = JoinGridTab::All;
                        true
                    } else {
                        false
                    }
                }
                TabMode::Hidden => {
                    state.bar_filter = None;
                    false
                }
            }
        }
        None => {
            state.bar_filter = None;
            if state.active_tab != JoinGridTab::All
                && state.effective_tab_mode(state.active_tab) == TabMode::ReadOnlySubGrid
            {
                state.active_tab = JoinGridTab::All;
                true
            } else {
                false
            }
        }
    }
}

/// Whether `kf` corresponds to a duplicating key on the multiplying side of the
/// current profile (`matched_non_duplicate_key_leaves_duplicates_tab_for_matched`).
fn key_is_duplicated_for_tab(state: &JoinWorkbenchState, kf: &KeyFilter) -> bool {
    let Some(profile) = state.profile.as_ref() else {
        return false;
    };
    let Some(val) = kf.value.as_deref() else {
        return false;
    };
    if profile.top_duplicate_keys.iter().any(|d| {
        d.display_value == val || (!kf.key_values.is_empty() && d.key_values == kf.key_values)
    }) {
        return true;
    }
    profile.matched_keys.iter().any(|m| {
        let same =
            m.display_value == val || (!kf.key_values.is_empty() && m.key_values == kf.key_values);
        if !same {
            return false;
        }
        match state.kind {
            JoinKind::Right => m.left_rows > 1,
            JoinKind::Left | JoinKind::Inner | JoinKind::Full => m.right_rows > 1,
            JoinKind::Semi | JoinKind::Anti | JoinKind::Cross => false,
        }
    })
}

/// Shared compatibility rule telling whether `tab` can display rows matching
/// `kf` (`select_tab_clears_incompatible_key_filter_on_all_and_live_slices`).
fn key_filter_fits_tab(state: &JoinWorkbenchState, kf: &KeyFilter, tab: JoinGridTab) -> bool {
    if state.effective_tab_mode(tab) == TabMode::Hidden {
        return false;
    }
    if kf.matched {
        match tab {
            JoinGridTab::Matched => true,
            JoinGridTab::DuplicateKeys => key_is_duplicated_for_tab(state, kf),
            JoinGridTab::All => {
                state.effective_tab_mode(JoinGridTab::Matched) == TabMode::SurvivingSlice
            }
            JoinGridTab::LeftUnmatched | JoinGridTab::RightUnmatched => false,
        }
    } else {
        let target = match kf.side {
            CleanSide::Left => JoinGridTab::LeftUnmatched,
            CleanSide::Right => JoinGridTab::RightUnmatched,
        };
        if tab == target {
            true
        } else if tab == JoinGridTab::All {
            kf.value.is_some() && state.effective_tab_mode(target) == TabMode::SurvivingSlice
        } else {
            false
        }
    }
}

/// Switch `state.active_tab` to `tab`, clearing `bar_filter` and dropping any
/// `key_filter` that `tab` cannot honour
/// (`select_tab_clears_incompatible_key_filter_on_all_and_live_slices`).
fn apply_select_tab(state: &mut JoinWorkbenchState, tab: JoinGridTab) {
    state.active_tab = tab;
    state.bar_filter = None;
    let keep = state
        .key_filter
        .as_ref()
        .is_some_and(|kf| key_filter_fits_tab(state, kf, tab));
    if !keep {
        state.key_filter = None;
    }
}

/// Apply a key-value click from Columns 2 or 3 to `state`, returning `true`
/// when any read-only sub-grid cache needs to be reset
/// (`key_filter_toggle_routes_matched_and_unmatched_keys_without_dead_highlight`).
fn apply_key_filter_toggle(state: &mut JoinWorkbenchState, kf: Option<KeyFilter>) -> bool {
    let was_subgrid = state.effective_tab_mode(state.active_tab) == TabMode::ReadOnlySubGrid;
    let Some(filter) = kf else {
        state.key_filter = None;
        return was_subgrid;
    };
    if !key_filter_fits_tab(state, &filter, state.active_tab) {
        let target = if filter.matched {
            JoinGridTab::Matched
        } else {
            match filter.side {
                CleanSide::Left => JoinGridTab::LeftUnmatched,
                CleanSide::Right => JoinGridTab::RightUnmatched,
            }
        };
        if !key_filter_fits_tab(state, &filter, target) {
            state.key_filter = None;
            return was_subgrid;
        }
        state.active_tab = target;
    }
    state.bar_filter = None;
    state.key_filter = Some(filter);
    was_subgrid || state.effective_tab_mode(state.active_tab) == TabMode::ReadOnlySubGrid
}

/// Build a source-table `WHERE` predicate for `state.key_filter` when viewing a
/// read-only diagnostic sub-grid whose source table can filter `kf`
/// (`subgrid_key_filter_wraps_source_query_and_filters_matching_rows`).
fn build_subgrid_key_filter_where(state: &JoinWorkbenchState) -> Option<String> {
    if state.effective_tab_mode(state.active_tab) != TabMode::ReadOnlySubGrid {
        return None;
    }
    let kf = state.key_filter.as_ref()?;
    let source_side = subgrid_source_side(state.kind, state.active_tab)?;
    if !key_filter_fits_tab(state, kf, state.active_tab) || state.clauses.is_empty() {
        return None;
    }
    fn col_for(source_side: CleanSide, clause: &JoinClause) -> &str {
        match source_side {
            CleanSide::Left => clause.left_column.as_str(),
            CleanSide::Right => clause.right_column.as_str(),
        }
    }
    let mut checks = Vec::new();
    if kf.value.is_none() {
        for clause in &state.clauses {
            checks.push(format!(
                "{} IS NULL",
                quote_ident(col_for(source_side, clause))
            ));
        }
        return (!checks.is_empty()).then(|| checks.join(" OR "));
    }
    let vals: Vec<&str> = if !kf.key_values.is_empty() {
        kf.key_values.iter().map(String::as_str).collect()
    } else if let Some(v) = kf.value.as_deref() {
        vec![v]
    } else {
        Vec::new()
    };
    let use_normalised = kf.matched && state.cleaning.normalise.any();
    for (clause, val) in state.clauses.iter().zip(vals.iter()) {
        let col_expr = format!(
            "CAST({} AS VARCHAR)",
            quote_ident(col_for(source_side, clause))
        );
        let val_expr = quote_sql_str(val);
        if use_normalised {
            checks.push(format!(
                "{} = {}",
                normalised_key_expr(&col_expr, state.cleaning.normalise),
                normalised_key_expr(&val_expr, state.cleaning.normalise),
            ));
        } else {
            checks.push(format!("{col_expr} = {val_expr}"));
        }
    }
    (!checks.is_empty()).then(|| checks.join(" AND "))
}

/// Build the ephemeral `WHERE` predicate for a surviving-output tab, stacked
/// bar slice, and/or key-value cross-filter.
fn build_ephemeral_where(
    state: &JoinWorkbenchState,
    output_cols: &[String],
    left_source_cols: &[String],
    right_source_cols: &[String],
) -> Option<String> {
    if state.effective_tab_mode(state.active_tab) != TabMode::SurvivingSlice {
        return None;
    }
    let (left_probes, right_probes) =
        resolve_probe_columns(state, output_cols, left_source_cols, right_source_cols);
    let mut parts = Vec::new();
    if let Some(tab_pred) =
        surviving_slice_predicate(state.kind, state.active_tab, &left_probes, &right_probes)
    {
        parts.push(format!("({tab_pred})"));
    }
    if let Some(bar) = state.bar_filter {
        let bar_tab = match bar {
            BarSlice::LeftIncluded | BarSlice::RightIncluded => JoinGridTab::Matched,
            BarSlice::LeftExcluded => JoinGridTab::LeftUnmatched,
            BarSlice::RightExcluded => JoinGridTab::RightUnmatched,
        };
        if let Some(bar_pred) =
            surviving_slice_predicate(state.kind, bar_tab, &left_probes, &right_probes)
        {
            parts.push(format!("({bar_pred})"));
        }
    }
    if let Some(kf) = &state.key_filter {
        if let Some(pred) = build_key_filter_predicate(state, kf, output_cols) {
            parts.push(format!("({pred})"));
        }
    }
    (!parts.is_empty()).then(|| parts.join(" AND "))
}

fn build_key_filter_predicate(
    state: &JoinWorkbenchState,
    kf: &KeyFilter,
    output_cols: &[String],
) -> Option<String> {
    if state.clauses.is_empty() {
        return None;
    }
    let find_out = |name: &str| -> Option<String> {
        output_cols
            .iter()
            .find(|c| c.eq_ignore_ascii_case(name))
            .cloned()
    };
    let resolve_key_col = |clause: &JoinClause| -> Option<String> {
        match kf.side {
            CleanSide::Left => find_out(&clause.left_column),
            CleanSide::Right => {
                let pfx = state.prefix.trim();
                if !pfx.is_empty() {
                    if let Some(c) = find_out(&format!("{pfx}{}", clause.right_column)) {
                        return Some(c);
                    }
                }
                find_out(&format!("{}_{}", state.right_table, clause.right_column))
                    .or_else(|| find_out(&clause.right_column))
                    .or_else(|| find_out(&clause.left_column))
            }
        }
    };
    let mut checks = Vec::new();
    if kf.value.is_none() {
        for clause in &state.clauses {
            if let Some(col) = resolve_key_col(clause) {
                checks.push(format!("{} IS NULL", quote_ident(&col)));
            }
        }
        return (!checks.is_empty()).then(|| checks.join(" OR "));
    }
    let vals: Vec<&str> = if !kf.key_values.is_empty() {
        kf.key_values.iter().map(String::as_str).collect()
    } else if let Some(v) = kf.value.as_deref() {
        vec![v]
    } else {
        Vec::new()
    };
    let use_normalised = kf.matched && state.cleaning.normalise.any();
    for (clause, val) in state.clauses.iter().zip(vals.iter()) {
        if let Some(col) = resolve_key_col(clause) {
            let col_expr = format!("CAST({} AS VARCHAR)", quote_ident(&col));
            let val_expr = quote_sql_str(val);
            if use_normalised {
                checks.push(format!(
                    "{} = {}",
                    normalised_key_expr(&col_expr, state.cleaning.normalise),
                    normalised_key_expr(&val_expr, state.cleaning.normalise),
                ));
            } else {
                checks.push(format!("{col_expr} = {val_expr}"));
            }
        }
    }
    (!checks.is_empty()).then(|| checks.join(" AND "))
}

/// Draw the inline Model-view Drop confirmation bar when dropping a
/// relationship that owns a materialised Protocol step.
pub(super) fn draw_drop_confirm_bar(
    ui: &mut egui::Ui,
    confirm: &PendingDropConfirm,
    mode: Mode,
) -> Option<DropConfirmChoice> {
    let dark = mode.is_dark();
    let sem = semantic(dark);
    let amber = if dark {
        scales::AMBER_DARK
    } else {
        scales::AMBER_LIGHT
    };
    let mut choice = None;
    let step_name = confirm
        .plan
        .materialised_step
        .as_deref()
        .unwrap_or("the join step");
    let readers = &confirm.plan.downstream_readers;
    let message = if readers.is_empty() {
        format!(
            "Drop relationship {}? Materialised step {} will stay in the Protocol unless removed.",
            confirm.rel_name, step_name
        )
    } else {
        format!(
            "Drop relationship {}? Materialised step {} stays in the Protocol because downstream steps or charts read it ({}).",
            confirm.rel_name,
            step_name,
            readers.join(", ")
        )
    };
    egui::Frame::new()
        .fill(chrome::colour(amber[2]))
        .stroke(egui::Stroke::new(1.0, chrome::colour(amber[6])))
        .corner_radius(radius::NONE)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_4 as i8,
            spacing::SPACE_2 as i8,
        ))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = spacing::SPACE_3;
                ui.label(
                    egui::RichText::new(message)
                        .small()
                        .color(chrome::colour(amber[10])),
                );
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Drop relationship only")
                                .small()
                                .color(chrome::colour(sem.text.primary)),
                        )
                        .fill(chrome::colour(sem.surfaces.raised)),
                    )
                    .clicked()
                {
                    choice = Some(DropConfirmChoice::DropRelationshipOnly);
                }
                if readers.is_empty()
                    && ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!("Also remove step {step_name}"))
                                    .small()
                                    .color(chrome::colour(amber[10])),
                            )
                            .fill(chrome::colour(sem.surfaces.raised)),
                        )
                        .clicked()
                {
                    choice = Some(DropConfirmChoice::DropRelationshipAndStep);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(DropConfirmChoice::Cancel);
                }
            });
        });
    choice
}

/// Draw the top-docked Join Profile workbench, tab bar, and optional read-only
/// diagnostic sub-grid inside the Grid pane body, returning the remaining body
/// rect for the live Grid table (or `None` when the read-only diagnostic
/// sub-grid occupied the body instead).
pub(super) fn draw_grid_join_in_body(
    ui: &mut egui::Ui,
    body: egui::Rect,
    overlay: &mut GridJoinOverlay<'_>,
    mode: Mode,
) -> Option<egui::Rect> {
    let mut rest = body;
    // 1. Top-docked workbench or 28 pt collapsed strip.
    let wb_height = if overlay.state.expanded {
        overlay
            .state
            .expanded_height(rest.height() * 0.55)
            .min(rest.height())
    } else {
        COLLAPSED_STRIP_HEIGHT
    };
    let wb_rect = egui::Rect::from_min_size(rest.min, egui::vec2(rest.width(), wb_height));
    let mut wb_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(wb_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    wb_ui.shrink_clip_rect(wb_rect);
    let (wb_actions, wb_drawn) = if overlay.state.expanded {
        draw_workbench(
            &mut wb_ui,
            overlay.state,
            overlay.mode_ctx,
            overlay.left_cols,
            overlay.right_cols,
            mode,
        )
    } else {
        draw_collapsed_strip(&mut wb_ui, overlay.state, mode)
    };
    let wb_bottom = wb_drawn.rect.max.y.max(wb_rect.min.y).min(rest.max.y);
    overlay.actions.extend(wb_actions);
    overlay.workbench_drawn = Some(wb_drawn);
    rest.min.y = wb_bottom;

    // 2. Join Grid filter tab strip directly above the Grid table rows.
    if rest.height() > 24.0 {
        let mut tabs_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rest)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        tabs_ui.shrink_clip_rect(rest);
        let (tab_actions, tabs_drawn) = draw_join_grid_tabs(&mut tabs_ui, overlay.state, mode);
        let tabs_bottom = tabs_drawn.rect.max.y.max(rest.min.y).min(rest.max.y);
        overlay.actions.extend(tab_actions);
        overlay.tabs_drawn = Some(tabs_drawn);
        rest.min.y = tabs_bottom;
    }

    // 3. Read-only diagnostic sub-grid replaces the live Grid table rows when
    //    the active tab operates over a source table (`TabMode::ReadOnlySubGrid`).
    if overlay.state.effective_tab_mode(overlay.state.active_tab) == TabMode::ReadOnlySubGrid {
        draw_readonly_subgrid(
            ui,
            rest,
            overlay.subgrid_page,
            overlay.subgrid_loading,
            overlay.subgrid_error,
            mode,
        );
        return None;
    }
    Some(rest)
}

fn draw_readonly_subgrid(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    page: Option<&GridPage>,
    loading: bool,
    error: Option<&str>,
    mode: Mode,
) {
    let sem = semantic(mode.is_dark());
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(rect);
    if let Some(err) = error {
        child.add_space(spacing::SPACE_6);
        child.horizontal(|ui| {
            ui.add_space(spacing::SPACE_4);
            ui.label(
                egui::RichText::new(format!("Could not load diagnostic rows: {err}"))
                    .small()
                    .color(chrome::colour(sem.text.secondary)),
            );
        });
        return;
    }
    let Some(page) = page else {
        child.add_space(spacing::SPACE_6);
        child.horizontal(|ui| {
            ui.add_space(spacing::SPACE_4);
            let msg = if loading {
                "Loading diagnostic rows\u{2026}"
            } else {
                "No diagnostic rows to display."
            };
            ui.label(
                egui::RichText::new(msg)
                    .small()
                    .color(chrome::colour(sem.text.muted)),
            );
        });
        return;
    };
    if page.columns.is_empty() || page.rows.is_empty() {
        child.add_space(spacing::SPACE_6);
        child.horizontal(|ui| {
            ui.add_space(spacing::SPACE_4);
            ui.label(
                egui::RichText::new("No matching diagnostic rows.")
                    .small()
                    .color(chrome::colour(sem.text.muted)),
            );
        });
        return;
    }
    let mut rows = PreviewRows::whole(page);
    let widths = BTreeMap::new();
    let _ = crate::data_grid::show_table_sized(
        &mut child,
        "join-diagnostic-subgrid",
        mode,
        &mut rows,
        TableOptions {
            widths: ColumnWidths::Natural,
            header: HeaderStyle::Plain,
            set: &widths,
            cursor: None,
            column_roles: None,
        },
    );
}

impl MeridianApp {
    // -----------------------------------------------------------------------
    // Public test hooks
    // -----------------------------------------------------------------------

    /// Telemetry recorded by the Join Profile workbench or collapsed strip on
    /// the last drawn frame, if any.
    #[must_use]
    pub fn join_workbench_drawn(&self) -> Option<&JoinWorkbenchDrawn> {
        self.join_workbench.drawn.as_ref()
    }

    /// Text rendered inside the collapsed 1-line Join Profile strip on the last
    /// drawn frame, if collapsed.
    #[must_use]
    pub fn join_strip_text(&self) -> Option<&str> {
        self.join_workbench
            .drawn
            .as_ref()
            .and_then(|d| d.collapsed_strip_text.as_deref())
    }

    /// Telemetry recorded by the Join Grid filter tab strip on the last drawn
    /// frame, if any.
    #[must_use]
    pub fn join_grid_tabs_drawn(&self) -> Option<&JoinGridTabsDrawn> {
        self.join_workbench.tabs_drawn.as_ref()
    }

    /// Whether the Grid currently displays a read-only diagnostic sub-grid
    /// (`TabMode::ReadOnlySubGrid`).
    #[must_use]
    pub fn is_join_subgrid_readonly(&self) -> bool {
        if self.model.as_deref().is_some_and(super::ModelDoc::shown) {
            return false;
        }
        let grid_visible = matches!(
            self.canvas_holds(),
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            }
        ) || (self.split_open && self.split_partner().is_some());
        if !grid_visible {
            return false;
        }
        let in_grid = matches!(
            self.join_workbench.context_key,
            Some(
                JoinWorkbenchContextKey::GridDraft { .. }
                    | JoinWorkbenchContextKey::GridCommitted { .. }
            )
        );
        if !in_grid {
            return false;
        }
        self.join_workbench
            .state
            .as_ref()
            .is_some_and(|s| s.effective_tab_mode(s.active_tab) == TabMode::ReadOnlySubGrid)
    }

    /// Reset active diagnostic tabs and ephemeral filters when the canvas
    /// leaves Grid view (for example switching to Graph, Chart, or Draft).
    pub(super) fn reset_join_grid_filters_on_leave(&mut self) {
        if let Some(state) = self.join_workbench.state.as_mut() {
            if matches!(
                self.join_workbench.context_key,
                Some(
                    JoinWorkbenchContextKey::GridDraft { .. }
                        | JoinWorkbenchContextKey::GridCommitted { .. }
                )
            ) {
                state.active_tab = JoinGridTab::All;
                state.bar_filter = None;
                state.key_filter = None;
            }
        }
        self.charts.doc.ephemeral_grid_condition = None;
        self.join_workbench.subgrid_last_key = None;
    }

    // -----------------------------------------------------------------------
    // Review Focus #5 guards & mode helpers
    // -----------------------------------------------------------------------

    /// Whether the active operation being authored uses the top-docked Join
    /// Profile workbench instead of the narrow right-rail Operation form.
    pub(super) fn making_uses_join_workbench(&self) -> bool {
        self.charts
            .doc
            .making()
            .is_some_and(|m| m.spec.long_name == "join-tables")
    }

    /// Whether an ephemeral surviving-output diagnostic slice is currently
    /// active on the Grid (tab other than `All`, bar filter, or key filter).
    pub(super) fn has_active_join_ephemeral_slice(&self) -> bool {
        if self.charts.doc.ephemeral_grid_condition.is_some() {
            return true;
        }
        let in_grid = matches!(
            self.join_workbench.context_key,
            Some(
                JoinWorkbenchContextKey::GridDraft { .. }
                    | JoinWorkbenchContextKey::GridCommitted { .. }
            )
        );
        in_grid
            && self.join_workbench.state.as_ref().is_some_and(|s| {
                s.effective_tab_mode(s.active_tab) == TabMode::SurvivingSlice
                    && (s.active_tab != JoinGridTab::All
                        || s.bar_filter.is_some()
                        || s.key_filter.is_some())
            })
    }

    /// Clear any active ephemeral surviving-output slice and post a status-band
    /// notice so the following Grid operation or Chart acts on the full joined
    /// table.
    pub(super) fn clear_join_ephemeral_slice(&mut self, ctx: &egui::Context, notice: &str) {
        if let Some(state) = self.join_workbench.state.as_mut() {
            state.active_tab = JoinGridTab::All;
            state.bar_filter = None;
            state.key_filter = None;
        }
        self.charts.doc.ephemeral_grid_condition = None;
        self.say_operation(ctx, notice.to_string());
        if self.making_uses_join_workbench() {
            self.send_draft();
        }
        ctx.request_repaint();
    }

    /// Refuse a Grid shaping operation, foot-row filter/sort, or Chart creation
    /// while a read-only diagnostic sub-grid is active, posting a status-band
    /// explanation.
    pub(super) fn refuse_if_join_subgrid_readonly(
        &mut self,
        ctx: &egui::Context,
        action_desc: &str,
    ) -> bool {
        if !self.is_join_subgrid_readonly() {
            return false;
        }
        self.say_operation(
            ctx,
            format!(
                "Diagnostic sub-grids are read-only; switch to All output or open the source table to {action_desc}."
            ),
        );
        true
    }

    /// Auto-collapse a committed join workbench to its 28 pt 1-line strip when
    /// the explorer switches the joined node to `Chart` or `Split` view.
    pub(super) fn auto_collapse_committed_join_for_chart_or_split(&mut self) {
        if let Some(JoinWorkbenchContextKey::GridCommitted { dir, step_name }) =
            self.join_workbench.context_key.clone()
        {
            if let Some(state) = self.join_workbench.state.as_mut() {
                state.expanded = false;
            }
            self.join_workbench
                .collapsed_overrides
                .insert((dir, step_name), true);
            self.join_workbench.default_collapse_applied = true;
        }
    }

    /// Build a [`JoinDraftRead`] describing the live `join-tables` draft's
    /// profile request, optional cleaned SQL override, optional ephemeral slice
    /// predicate, and optional read-only sub-grid SQL.
    pub(super) fn build_join_draft_read(
        &mut self,
        step_name: &str,
        making: &crate::app::Making,
    ) -> Option<(Option<String>, JoinDraftRead)> {
        if making.spec.long_name != "join-tables" {
            return None;
        }
        let state = self
            .join_workbench
            .state
            .as_ref()
            .filter(|_| {
                matches!(
                    self.join_workbench.context_key,
                    Some(JoinWorkbenchContextKey::GridDraft { .. })
                )
            })
            .cloned()
            .unwrap_or_else(|| workbench_state_from_making(making));
        let profile_req = build_profile_request(&state);
        let (prelude, override_sql) = match build_draft_cleaned_override(step_name, &state) {
            Some((pre, sql)) => (pre, Some(sql)),
            None => (None, None),
        };
        let output_cols: Vec<String> = making
            .answer
            .as_ref()
            .map(|a| a.page.columns.iter().map(|c| c.name.clone()).collect())
            .unwrap_or_default();
        let (left_cols, right_cols) = self.join_workbench_table_columns(
            &state.left_table,
            &state.right_table,
            &state.clauses,
        );
        let slice_where = build_ephemeral_where(&state, &output_cols, &left_cols, &right_cols);
        let subgrid_filter = build_subgrid_key_filter_where(&state);
        let subgrid_sql = if state.effective_tab_mode(state.active_tab) == TabMode::ReadOnlySubGrid
        {
            crate::join_profile_worker::build_subgrid_sql(
                &profile_req,
                state.active_tab,
                SUBGRID_ROW_LIMIT,
                subgrid_filter.as_deref(),
            )
        } else {
            None
        };
        Some((
            prelude,
            JoinDraftRead {
                profile_req,
                override_sql,
                slice_where,
                subgrid_sql,
            },
        ))
    }

    /// Seed or refresh `GridDraft` workbench state from an active `join-tables`
    /// `Making`.
    pub(super) fn sync_join_draft_from_making(&mut self) {
        let Some(making) = self.charts.doc.making() else {
            return;
        };
        if making.spec.long_name != "join-tables" {
            return;
        }
        let left_table = making.draft.on.clone().unwrap_or_default();
        let right_table = making
            .draft
            .reads
            .first()
            .map(|(_, t)| t.clone())
            .unwrap_or_default();
        let key = JoinWorkbenchContextKey::GridDraft {
            left_table,
            right_table,
        };
        let fresh = workbench_state_from_making(making);
        if self.join_workbench.context_key.as_ref() != Some(&key) {
            self.join_workbench.state = Some(fresh);
            self.join_workbench.mode = Some(JoinWorkbenchMode::GridDraft);
            self.join_workbench.context_key = Some(key);
            self.join_workbench.subgrid_page = None;
            self.join_workbench.subgrid_loading = false;
            self.join_workbench.subgrid_error = None;
            self.join_workbench.subgrid_last_key = None;
            self.join_workbench.profile_last_key = None;
        } else if let Some(state) = self.join_workbench.state.as_mut() {
            state.kind = fresh.kind;
            state.clauses = fresh.clauses;
            state.advanced_condition = fresh.advanced_condition;
            state.prefix = fresh.prefix;
        }
    }

    /// Copy freshly arrived live `JoinProfile` and optional read-only sub-grid
    /// `GridPage` from `DraftAnswer` into the active `GridDraft` workbench.
    pub(super) fn apply_join_draft_answer(
        &mut self,
        profile: Option<Result<JoinProfile, String>>,
        subgrid: Option<GridPage>,
    ) {
        if !matches!(
            self.join_workbench.context_key,
            Some(JoinWorkbenchContextKey::GridDraft { .. })
        ) {
            return;
        }
        if let Some(state) = self.join_workbench.state.as_mut() {
            match profile {
                Some(Ok(p)) => {
                    state.profile = Some(p);
                    state.loading = false;
                    state.error = None;
                    self.join_workbench.subgrid_error = None;
                }
                Some(Err(why))
                    if !state.kind.needs_keys()
                        || !state.clauses.is_empty()
                        || state.is_custom_condition_active() =>
                {
                    self.join_workbench.subgrid_page = None;
                    self.join_workbench.subgrid_loading = false;
                    self.join_workbench.subgrid_error = Some(why.clone());
                    state.show_profile_error(why);
                    state.loading = false;
                }
                // A draft still to be given its keys is unfinished, not at fault, so
                // what an earlier condition left goes and nothing replaces it.
                Some(Err(_)) => {
                    state.profile = None;
                    state.loading = false;
                    state.error = None;
                    self.join_workbench.subgrid_page = None;
                    self.join_workbench.subgrid_error = None;
                }
                None => {}
            }
        }
        if let Some(page) = subgrid {
            self.join_workbench.subgrid_page = Some(page);
            self.join_workbench.subgrid_loading = false;
            self.join_workbench.subgrid_error = None;
        }
    }

    /// Return the active [`crate::typed_sql::KeptJoinStep`] when keeping a
    /// `join-tables` draft that carries inline key cleaning (pre-join clean
    /// steps or normalisation), including temporary preview setup SQL so the
    /// kept step previews cleanly before Save. Standard cleaning-free drafts
    /// return `None` so Save records the exact previewed `StepRequest` and
    /// syncs `model.ossie.yaml` cleanly.
    pub(super) fn active_join_draft_commit_config(
        &self,
        step_name: &str,
    ) -> Option<crate::typed_sql::KeptJoinStep> {
        if !self.making_uses_join_workbench() {
            return None;
        }
        let state = self.join_workbench.state.as_ref()?;
        if state.cleaning.is_empty() {
            return None;
        }
        let setup_sql = build_draft_cleaned_override(step_name, state).and_then(|(pre, _)| pre);
        Some(crate::typed_sql::KeptJoinStep {
            config: build_commit_config(state, Some(step_name.to_string())),
            setup_sql,
        })
    }

    // -----------------------------------------------------------------------
    // Worker polling & Spine warning badges
    // -----------------------------------------------------------------------

    /// Poll completed async Join Profile / sub-grid results, schedule
    /// background Spine warning probes for committed join steps, and settle
    /// any deferred `Deduplicate <table>` action.
    pub(super) fn poll_join_workbench(&mut self, ctx: &egui::Context) {
        let mut any_arrived = false;
        for result in self.join_workbench.worker.poll() {
            any_arrived = true;
            match result {
                JoinProfileEvent::Profile {
                    key,
                    background: is_spine_probe,
                    result: profile,
                } => {
                    if let Ok(p) = &profile {
                        let is_clean_committed_foreground = !is_spine_probe
                            && self.join_workbench.profile_last_key.as_ref() == Some(&key)
                            && matches!(
                                &self.join_workbench.context_key,
                                Some(JoinWorkbenchContextKey::GridCommitted { dir, step_name })
                                    if *dir == key.dir && step_name.eq_ignore_ascii_case(&key.key_id)
                            )
                            && matches!(
                                &self.join_workbench.mode,
                                Some(JoinWorkbenchMode::GridCommitted { dirty: false, .. })
                            );
                        if is_spine_probe || is_clean_committed_foreground {
                            let map_key = (key.dir.clone(), key.key_id.to_ascii_lowercase());
                            if let Some(mark) = join_profile_warning_mark(p) {
                                self.join_workbench.spine_warnings.insert(map_key, mark);
                            } else {
                                self.join_workbench.spine_warnings.remove(&map_key);
                            }
                        }
                    }
                    if !is_spine_probe {
                        let mut model_edge_to_project: Option<(PathBuf, String, JoinProfile)> =
                            None;
                        let matches_active = match &self.join_workbench.context_key {
                            Some(JoinWorkbenchContextKey::ModelEdge { dir, relationship }) => {
                                *dir == key.dir && relationship == &key.key_id
                            }
                            Some(JoinWorkbenchContextKey::GridCommitted { dir, step_name }) => {
                                *dir == key.dir && step_name.eq_ignore_ascii_case(&key.key_id)
                            }
                            _ => false,
                        };
                        if matches_active {
                            if let Some(state) = self.join_workbench.state.as_mut() {
                                state.loading = false;
                                match profile {
                                    Ok(p) => {
                                        if matches!(
                                            self.join_workbench.context_key,
                                            Some(JoinWorkbenchContextKey::GridCommitted { .. })
                                        ) && !self.join_workbench.default_collapse_applied
                                        {
                                            state.expanded =
                                                profile_has_any_warning(&p, state.kind);
                                            self.join_workbench.default_collapse_applied = true;
                                        }
                                        if let Some(JoinWorkbenchContextKey::ModelEdge {
                                            dir,
                                            relationship,
                                        }) = &self.join_workbench.context_key
                                        {
                                            model_edge_to_project = Some((
                                                dir.clone(),
                                                relationship.clone(),
                                                p.clone(),
                                            ));
                                        }
                                        state.profile = Some(p);
                                        state.error = None;
                                    }
                                    Err(err) => {
                                        state.show_profile_error(err);
                                    }
                                }
                            }
                        }
                        if let Some((edge_dir, rel_name, live_profile)) = model_edge_to_project {
                            if let Some(model_doc) = self.model.as_mut() {
                                if model_doc.doc.protocol.dir == edge_dir
                                    && model_doc
                                        .doc
                                        .project_live_join_profile(&rel_name, &live_profile)
                                {
                                    ctx.request_repaint();
                                }
                            }
                        }
                    }
                }
                JoinProfileEvent::SubGrid { key, result: page } => {
                    let matches_active = matches!(
                        &self.join_workbench.context_key,
                        Some(JoinWorkbenchContextKey::GridCommitted { dir, step_name })
                            if *dir == key.profile_key.dir
                                && step_name.eq_ignore_ascii_case(&key.profile_key.key_id)
                    ) && self
                        .join_workbench
                        .state
                        .as_ref()
                        .is_some_and(|s| s.active_tab == key.tab);
                    if matches_active {
                        self.join_workbench.subgrid_loading = false;
                        match page {
                            Ok(p) => {
                                self.join_workbench.subgrid_page = Some(p);
                                self.join_workbench.subgrid_error = None;
                            }
                            Err(err) => {
                                self.join_workbench.subgrid_error = Some(err);
                            }
                        }
                    }
                }
            }
        }

        // Queue background Spine warning probes for any committed join steps in
        // the open Protocol manifest.
        if let Some(dir) = self.active_protocol_dir() {
            self.queue_spine_join_probes(ctx, &dir);
            let warnings = self.join_workbench.spine_warnings_for_dir(&dir);
            // Match exact StepId casing from the Protocol model's manifest/steps.
            let mut keyed: BTreeMap<StepId, String> = BTreeMap::new();
            for step in self.protocol.doc.model.step_names() {
                if let Some(msg) = warnings.get(&step.to_ascii_lowercase()) {
                    keyed.insert(step, msg.clone());
                }
            }
            for (lower, msg) in &warnings {
                keyed.entry(lower.clone()).or_insert_with(|| msg.clone());
            }
            self.protocol.doc.model.set_join_warnings(keyed);
            if let Some(model_doc) = self.model.as_mut() {
                if model_doc.doc.protocol.dir == dir {
                    model_doc.set_join_warnings(warnings);
                }
            }
        }

        if self.join_workbench.worker.is_busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else if any_arrived {
            ctx.request_repaint();
        }

        // Settle a deferred `Deduplicate <table>` once the Grid holds the target table.
        if let Some(target_table) = self.join_workbench.pending_deduplicate_table.clone() {
            let held_matches = self
                .protocol
                .doc
                .model
                .table_label()
                .is_some_and(|l| l.eq_ignore_ascii_case(&target_table))
                || self
                    .model
                    .as_ref()
                    .and_then(|m| m.grid_table.as_deref())
                    .is_some_and(|t| t.eq_ignore_ascii_case(&target_table));
            if held_matches && !self.is_join_subgrid_readonly() {
                self.join_workbench.pending_deduplicate_table = None;
                let _ = self.start_operation_verb(ctx, "dedupe-rows");
            }
        }
    }

    fn active_protocol_dir(&self) -> Option<PathBuf> {
        if let Some(model) = &self.model {
            return Some(model.doc.protocol.dir.clone());
        }
        self.protocol
            .doc
            .model
            .manifest_dir()
            .map(Path::to_path_buf)
            .or_else(|| self.protocol.doc.model.source().map(|s| s.dir.clone()))
            .filter(|dir| !dir.as_os_str().is_empty())
    }

    fn preview_hooks(&self) -> crate::data_grid::PreviewHooks {
        self.charts.doc.preview_hooks().clone()
    }

    fn queue_spine_join_probes(&mut self, ctx: &egui::Context, dir: &Path) {
        if self.runs_folder(dir) || self.node_preview.runs_in(dir) {
            return;
        }
        let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
        let meta = std::fs::metadata(&manifest_path).ok();
        let mtime = meta.as_ref().and_then(|m| m.modified().ok());
        let len = meta.as_ref().map(|m| m.len());
        let needs_scan = self
            .join_workbench
            .spine_manifest_cache
            .as_ref()
            .is_none_or(|scan| scan.dir != dir || scan.mtime != mtime || scan.len != len);
        if needs_scan {
            let mut joins = Vec::new();
            if let Ok(manifest) = arc::spec::Manifest::load(dir) {
                for step in manifest.leaves() {
                    if let Some(header) = header_from_recorded_step(dir, &step.name) {
                        joins.push((step.name.clone(), header));
                    }
                }
            }
            self.join_workbench.spine_manifest_cache = Some(SpineManifestScan {
                dir: dir.to_path_buf(),
                mtime,
                len,
                joins,
            });
        }
        let joins = self
            .join_workbench
            .spine_manifest_cache
            .as_ref()
            .map(|s| s.joins.clone())
            .unwrap_or_default();
        if joins.is_empty() {
            return;
        }
        let mut fallback: Option<Option<crate::typed_sql::TypedSource>> = None;
        let hooks = self.preview_hooks();
        for (step_name, header) in joins {
            let req = profile_request_from_header(&header);
            let mut cache_key = JoinProfileCacheKey::for_request(dir, &step_name, &req);
            let fb = if cache_key.db_len.is_none() {
                let src = fallback
                    .get_or_insert_with(|| self.typed_source(None))
                    .clone();
                cache_key = cache_key.with_fallback_sources(src.as_ref());
                src
            } else {
                None
            };
            if let Some(hit) = self.join_workbench.worker.cached_profile(&cache_key) {
                if let Ok(cached) = hit {
                    let map_key = (dir.to_path_buf(), step_name.to_ascii_lowercase());
                    if let Some(mark) = join_profile_warning_mark(cached) {
                        self.join_workbench.spine_warnings.insert(map_key, mark);
                    } else {
                        self.join_workbench.spine_warnings.remove(&map_key);
                    }
                }
                continue;
            }
            let wake_ctx = ctx.clone();
            let _ = self.join_workbench.worker.ensure_step_profile(
                cache_key,
                req,
                fb,
                hooks.clone(),
                move || wake_ctx.request_repaint(),
            );
        }
    }

    // -----------------------------------------------------------------------
    // Model view bottom-docked workbench
    // -----------------------------------------------------------------------

    /// Synchronise the Join Profile workbench with the selected Model
    /// relationship edge, queuing an async profile when needed.
    pub(super) fn sync_model_join_workbench(&mut self, ctx: &egui::Context) -> bool {
        let Some(model_doc) = self.model.as_ref().filter(|m| m.shown()) else {
            return false;
        };
        if model_doc.doc.picker().is_some() {
            self.join_workbench.clear_model_state();
            return false;
        }
        let Some(Selection::Relationship(rel_name)) = model_doc.doc.focus.selected.clone() else {
            self.join_workbench.clear_model_state();
            return false;
        };
        let Some(rel) = model_doc
            .doc
            .model
            .relationships
            .iter()
            .find(|r| r.name == rel_name)
            .cloned()
        else {
            self.join_workbench.clear_model_state();
            return false;
        };
        let dir = model_doc.doc.protocol.dir.clone();
        let key = JoinWorkbenchContextKey::ModelEdge {
            dir: dir.clone(),
            relationship: rel_name.clone(),
        };
        let schema_warning = self
            .join_workbench
            .pending_model_rewrite
            .as_ref()
            .filter(|p| p.rel_name == rel_name)
            .map(|p| p.warning.clone());
        let mode_ctx = JoinWorkbenchMode::ModelEdge {
            relationship: rel_name.clone(),
            is_proposal: rel.meta.grade == Grade::Possible
                && rel.meta.decided_by != DecidedBy::Analyst,
            materialised_step: rel.meta.materialised_step.clone(),
            schema_warning,
        };
        if self.join_workbench.context_key.as_ref() != Some(&key) {
            let state = workbench_state_from_relationship(&rel);
            self.join_workbench.state = Some(state);
            self.join_workbench.context_key = Some(key);
            self.join_workbench.profile_last_key = None;
            self.join_workbench.pending_drop_confirm = None;
        }
        self.join_workbench.mode = Some(mode_ctx);

        let req_opt = self
            .join_workbench
            .state
            .as_ref()
            .map(build_profile_request);
        if let Some(req) = req_opt {
            if !self.runs_folder(&dir) && !self.node_preview.runs_in(&dir) {
                let mut cache_key = JoinProfileCacheKey::for_request(&dir, &rel_name, &req);
                let fallback = if cache_key.db_len.is_none() {
                    let src = self.model_warm_preview_fallback(&req.left_table, &req.right_table);
                    cache_key = cache_key.with_fallback_sources(src.as_ref());
                    src
                } else {
                    None
                };
                if self.join_workbench.profile_last_key.as_ref() != Some(&cache_key) {
                    self.join_workbench.profile_last_key = Some(cache_key.clone());
                    let hooks = self.preview_hooks();
                    let wake_ctx = ctx.clone();
                    let cached_res = self.join_workbench.worker.request_profile(
                        cache_key,
                        req,
                        fallback,
                        hooks,
                        move || wake_ctx.request_repaint(),
                    );
                    let mut project_profile = None;
                    if let Some(state) = self.join_workbench.state.as_mut() {
                        if let Some(res) = cached_res {
                            state.loading = false;
                            match res {
                                Ok(cached) => {
                                    project_profile = Some(cached.clone());
                                    state.profile = Some(cached);
                                    state.error = None;
                                }
                                Err(err) => {
                                    state.show_profile_error(err);
                                }
                            }
                        } else {
                            state.loading = true;
                        }
                    }
                    if let (Some(live_profile), Some(model_doc)) =
                        (project_profile, self.model.as_mut())
                    {
                        if model_doc
                            .doc
                            .project_live_join_profile(&rel_name, &live_profile)
                        {
                            ctx.request_repaint();
                        }
                    }
                }
            }
        }
        true
    }

    /// Build a [`crate::typed_sql::TypedSource`] fallback for an unrun Model
    /// folder from its local CSV/Parquet/JSON source files so Model view can
    /// profile joins on `WarmPreview` before the first Protocol run.
    fn model_warm_preview_fallback(
        &self,
        left_table: &str,
        right_table: &str,
    ) -> Option<crate::typed_sql::TypedSource> {
        let model_doc = self.model.as_ref()?;
        let dir = &model_doc.doc.protocol.dir;
        let resolve_file = |table: &str| -> Option<PathBuf> {
            if let Some(src) = model_doc
                .doc
                .protocol
                .sources
                .tables
                .iter()
                .find(|t| t.name.eq_ignore_ascii_case(table))
            {
                if src.file.is_file() {
                    return Some(src.file.clone());
                }
            }
            let ds = model_doc
                .doc
                .model
                .datasets
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(table))?;
            let path = Path::new(&ds.source);
            let full = if path.is_absolute() {
                path.to_path_buf()
            } else {
                dir.join(path)
            };
            full.is_file().then_some(full)
        };
        let left_file = resolve_file(left_table)?;
        let right_file = resolve_file(right_table)?;
        let left_reader = brightfield_engine::FileReader::for_path(&left_file)?;
        brightfield_engine::FileReader::for_path(&right_file)?;
        let read_step = crate::generated::GeneratedStep {
            name: right_table.to_string(),
            effect: crate::generated::StepEffect::Generated("read-file".to_string()),
            on: left_table.to_string(),
            reads: Vec::new(),
            argument: format!(
                "CREATE OR REPLACE TABLE {} AS\nSELECT *\nFROM {};",
                quote_ident(right_table),
                quote_sql_str(&right_file.to_string_lossy()),
            ),
            extensions: Vec::new(),
        };
        Some(crate::typed_sql::TypedSource {
            data: left_file,
            reader: left_reader,
            root_table: left_table.to_string(),
            steps: vec![read_step],
            order: None,
            runner: self.runner.clone(),
            shown: crate::data_grid::Shown::new(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: crate::extensions_ensure::PreviewExtensionConfig::default(),
        })
    }

    /// Dispatch actions emitted by the Model view Join Profile workbench.
    pub(super) fn apply_model_join_actions(
        &mut self,
        ctx: &egui::Context,
        actions: Vec<JoinWorkbenchAction>,
        drop_choice: Option<DropConfirmChoice>,
    ) {
        if let Some(choice) = drop_choice {
            self.apply_model_drop_confirm_choice(ctx, choice);
        }
        let Some(JoinWorkbenchContextKey::ModelEdge { dir, relationship }) =
            self.join_workbench.context_key.clone()
        else {
            return;
        };
        let mut preview_blocked_toast_shown = false;
        for action in actions {
            match action {
                JoinWorkbenchAction::SetKind(_)
                | JoinWorkbenchAction::SetClauses(_)
                | JoinWorkbenchAction::SetAdvancedCondition(_)
                | JoinWorkbenchAction::SetPrefix(_)
                | JoinWorkbenchAction::SetNormalise(_)
                | JoinWorkbenchAction::AddMapping { .. }
                | JoinWorkbenchAction::RemoveMapping { .. }
                | JoinWorkbenchAction::ExcludeValue { .. }
                | JoinWorkbenchAction::RemoveExcludedValue { .. }
                | JoinWorkbenchAction::SetExcludeNulls { .. }
                | JoinWorkbenchAction::UndoAllCleaning => {
                    if self.reference_joins.preview_runs_in(&dir) {
                        self.restore_model_join_workbench_state(&relationship);
                        if !preview_blocked_toast_shown {
                            self.toasts.push(Toast::new(
                                Severity::Info,
                                "Wait for the reference-join preview to finish, then try again.",
                            ));
                            preview_blocked_toast_shown = true;
                        }
                        ctx.request_repaint();
                        continue;
                    }
                    let changed = self
                        .join_workbench
                        .state
                        .as_mut()
                        .is_some_and(|s| apply_state_edit_action(s, &action));
                    if changed {
                        self.join_workbench.pending_model_rewrite = None;
                        self.join_workbench.profile_last_key = None;
                        self.persist_model_join_workbench_edit(ctx, &relationship);
                    }
                }
                JoinWorkbenchAction::ToggleExpanded(_) => {
                    ctx.request_repaint();
                }
                JoinWorkbenchAction::MaterialiseStep => {
                    self.open_model_in_grid(ctx, &Selection::Relationship(relationship.clone()));
                }
                JoinWorkbenchAction::OpenStep(_) => {
                    self.open_model_in_grid(ctx, &Selection::Relationship(relationship.clone()));
                }
                JoinWorkbenchAction::ConfirmSchemaBreakingApply => {
                    if self.reference_joins.preview_runs_in(&dir) {
                        self.toasts.push(Toast::new(
                            Severity::Info,
                            "Wait for the reference-join preview to finish, then try again.",
                        ));
                        ctx.request_repaint();
                        return;
                    }
                    if let Some(pending) = self.join_workbench.pending_model_rewrite.take() {
                        let runner = self
                            .runner
                            .clone()
                            .or_else(|| self.model.as_ref().map(|m| m.doc.runner().clone()));
                        if let (Some(runner), Some(model_doc)) = (runner, self.model.as_mut()) {
                            self.join_workbench.worker.drain_dir(&dir);
                            self.reference_joins.drain_dir(&dir);
                            match rewrite_committed_join(
                                &runner,
                                &dir,
                                Some(&model_doc.doc.model),
                                &pending.step_name,
                                &pending.cfg,
                            ) {
                                Ok((updated_opt, _res)) => {
                                    if let Some(updated) = updated_opt {
                                        let _ = model_doc.doc.adopt_model_update(updated);
                                    }
                                    model_doc.invalidate_spine();
                                    self.charts.doc.versions_mut().invalidate();
                                    self.join_workbench.invalidate_dir(&dir);
                                    self.open_model_in_grid(
                                        ctx,
                                        &Selection::Relationship(pending.rel_name),
                                    );
                                }
                                Err(err) => {
                                    self.toasts.push(Toast::new(
                                        Severity::Error,
                                        crate::app::ended_as_a_sentence(&err),
                                    ));
                                }
                            }
                        }
                    }
                }
                JoinWorkbenchAction::CancelSchemaBreakingApply => {
                    self.join_workbench.pending_model_rewrite = None;
                    ctx.request_repaint();
                }
                JoinWorkbenchAction::KeepJoin => {
                    self.perform_model_action(ctx, ModelAction::Keep(relationship.clone()));
                }
                JoinWorkbenchAction::DropJoin => {
                    let plan = self.model.as_ref().map(|m| {
                        drop_model_join_plan(&m.doc.protocol.dir, &m.doc.model, &relationship)
                    });
                    if let Some(plan) = plan.filter(|p| p.materialised_step.is_some()) {
                        self.join_workbench.pending_drop_confirm = Some(PendingDropConfirm {
                            rel_name: relationship.clone(),
                            plan,
                        });
                        ctx.request_repaint();
                    } else {
                        self.perform_model_action(ctx, ModelAction::Drop(relationship.clone()));
                    }
                }
                JoinWorkbenchAction::ShowInFile => {
                    self.perform_model_action(ctx, ModelAction::ShowInFile);
                }
                _ => {}
            }
        }
    }

    fn apply_model_drop_confirm_choice(&mut self, ctx: &egui::Context, choice: DropConfirmChoice) {
        if !matches!(choice, DropConfirmChoice::Cancel)
            && self
                .model
                .as_ref()
                .is_some_and(|m| self.reference_joins.preview_runs_in(&m.doc.protocol.dir))
        {
            self.toasts.push(Toast::new(
                Severity::Info,
                "Wait for the reference-join preview to finish, then try again.",
            ));
            ctx.request_repaint();
            return;
        }
        let Some(confirm) = self.join_workbench.pending_drop_confirm.take() else {
            return;
        };
        match choice {
            DropConfirmChoice::Cancel => {
                ctx.request_repaint();
            }
            DropConfirmChoice::DropRelationshipOnly => {
                let Some(model_doc) = self.model.as_mut() else {
                    return;
                };
                match apply(
                    &model_doc.doc.model,
                    &Edit::DropJoin {
                        relationship: confirm.rel_name.clone(),
                    },
                ) {
                    Ok(updated) => match model_doc.doc.adopt_model_update(updated) {
                        Ok(()) => {
                            model_doc.doc.focus.selected = None;
                            model_doc.invalidate_spine();
                            self.toasts.push(Toast::new(
                                Severity::Success,
                                format!("Dropped relationship {}", confirm.rel_name),
                            ));
                        }
                        Err(e) => self.toasts.push(Toast::new(
                            Severity::Error,
                            crate::app::ended_as_a_sentence(&e),
                        )),
                    },
                    Err(e) => self.toasts.push(Toast::new(
                        Severity::Error,
                        crate::app::ended_as_a_sentence(&e.0),
                    )),
                }
                ctx.request_repaint();
            }
            DropConfirmChoice::DropRelationshipAndStep => {
                // Validate `Edit::DropJoin` against the model BEFORE deleting
                // any Protocol steps so a refused drop (for example a join a
                // dataset fold depends on) leaves `arcform.yaml` untouched and
                // reports the refusal to the analyst.
                let updated = match self.model.as_ref() {
                    Some(model_doc) => match apply(
                        &model_doc.doc.model,
                        &Edit::DropJoin {
                            relationship: confirm.rel_name.clone(),
                        },
                    ) {
                        Ok(updated) => Some(updated),
                        Err(e) => {
                            self.toasts.push(Toast::new(
                                Severity::Error,
                                crate::app::ended_as_a_sentence(&e.0),
                            ));
                            ctx.request_repaint();
                            return;
                        }
                    },
                    None => None,
                };
                let runner = self
                    .runner
                    .clone()
                    .or_else(|| self.model.as_ref().map(|m| m.doc.runner().clone()));
                let dir = self.model.as_ref().map(|m| m.doc.protocol.dir.clone());
                if let (Some(runner), Some(dir)) = (runner, dir.as_ref()) {
                    self.join_workbench.worker.drain_dir(dir);
                    self.reference_joins.drain_dir(dir);
                    if let Err(err) = remove_materialised_join_steps(&runner, dir, &confirm.plan) {
                        self.toasts.push(Toast::new(
                            Severity::Error,
                            crate::app::ended_as_a_sentence(&err),
                        ));
                        ctx.request_repaint();
                        return;
                    }
                    self.charts.doc.versions_mut().invalidate();
                    self.join_workbench.invalidate_dir(dir);
                }
                if let (Some(model_doc), Some(updated)) = (self.model.as_mut(), updated) {
                    if let Err(e) = model_doc.doc.adopt_model_update(updated) {
                        self.toasts.push(Toast::new(
                            Severity::Error,
                            crate::app::ended_as_a_sentence(&e),
                        ));
                    } else {
                        if let (Some(store), Some(dir)) = (&self.history, dir.as_deref()) {
                            store.refresh_latest_model(dir);
                        }
                        model_doc.doc.focus.selected = None;
                        model_doc.invalidate_spine();
                        self.toasts.push(Toast::new(
                            Severity::Success,
                            format!("Dropped {} and the step that created it", confirm.rel_name),
                        ));
                    }
                }
                ctx.request_repaint();
            }
        }
    }

    /// Rebuild the Model-view Join Profile workbench fields from `self.model`
    /// after an edit was refused, preserving UI-only presentation fields.
    fn restore_model_join_workbench_state(&mut self, rel_name: &str) {
        let Some(rel) = self.model.as_ref().and_then(|m| {
            m.doc
                .model
                .relationships
                .iter()
                .find(|r| r.name == rel_name)
                .cloned()
        }) else {
            self.join_workbench.clear_model_state();
            return;
        };
        let mut rebuilt = workbench_state_from_relationship(&rel);
        if let Some(prev) = self.join_workbench.state.as_ref() {
            rebuilt.expanded = prev.expanded;
            rebuilt.height = prev.height;
            rebuilt.active_tab = if tab_mode(rebuilt.kind, prev.active_tab) == TabMode::Hidden {
                JoinGridTab::All
            } else {
                prev.active_tab
            };
            rebuilt.bar_filter = prev.bar_filter;
            rebuilt.key_filter = prev.key_filter.clone();
            rebuilt.mapping_popover = prev.mapping_popover.clone();
            rebuilt.profile = prev.profile.clone();
            rebuilt.loading = prev.loading;
            rebuilt.error = prev.error.clone();
        }
        self.join_workbench.state = Some(rebuilt);
    }

    fn persist_model_join_workbench_edit(&mut self, ctx: &egui::Context, rel_name: &str) {
        if self
            .model
            .as_ref()
            .is_some_and(|m| self.reference_joins.preview_runs_in(&m.doc.protocol.dir))
        {
            self.restore_model_join_workbench_state(rel_name);
            self.toasts.push(Toast::new(
                Severity::Info,
                "Wait for the reference-join preview to finish, then try again.",
            ));
            ctx.request_repaint();
            return;
        }
        let Some(state) = self.join_workbench.state.as_ref() else {
            return;
        };
        let cfg = build_commit_config(state, None);
        let Some(model_doc) = self.model.as_mut() else {
            return;
        };
        let Some(existing_rel) = model_doc
            .doc
            .model
            .relationships
            .iter()
            .find(|r| r.name == rel_name)
            .cloned()
        else {
            return;
        };
        let mut updated = model_doc.doc.model.clone();
        let keys_changed = cfg.kind != JoinKind::Cross
            && !cfg.left_columns.is_empty()
            && cfg.left_columns.len() == cfg.right_columns.len()
            && (existing_rel.from_columns != cfg.left_columns
                || existing_rel.to_columns != cfg.right_columns);
        if keys_changed {
            match apply(
                &updated,
                &Edit::ChangeKeys {
                    relationship: rel_name.to_string(),
                    from_columns: cfg.left_columns.clone(),
                    to_columns: cfg.right_columns.clone(),
                },
            ) {
                Ok(next) => updated = next,
                Err(e) => {
                    self.toasts.push(Toast::new(
                        Severity::Error,
                        crate::app::ended_as_a_sentence(&e.0),
                    ));
                    return;
                }
            }
        }
        let key_cleaning = if cfg.kind == JoinKind::Cross || cfg.key_cleaning.is_empty() {
            None
        } else {
            Some(cfg.key_cleaning.clone())
        };
        let next = apply(
            &updated,
            &Edit::UpdateJoinMeta(Box::new(JoinMetaUpdate {
                relationship: rel_name.to_string(),
                join_kind: Some(cfg.kind.as_str().to_string()),
                prefix: cfg.prefix.clone(),
                materialised_step: existing_rel.meta.materialised_step.clone(),
                left_clean_step: existing_rel.meta.left_clean_step.clone(),
                right_clean_step: existing_rel.meta.right_clean_step.clone(),
                key_cleaning,
            })),
        );
        match next {
            Ok(next_model) => {
                if let Err(e) = model_doc.doc.adopt_model_update(next_model) {
                    self.toasts.push(Toast::new(
                        Severity::Error,
                        crate::app::ended_as_a_sentence(&e),
                    ));
                } else {
                    model_doc.invalidate_spine();
                    ctx.request_repaint();
                }
            }
            Err(e) => self.toasts.push(Toast::new(
                Severity::Error,
                crate::app::ended_as_a_sentence(&e.0),
            )),
        }
    }

    // -----------------------------------------------------------------------
    // Grid view workbench (Draft & Committed Join Steps)
    // -----------------------------------------------------------------------

    /// Detect the `(dir, step_name, header)` for the focused Grid table when it
    /// is a committed join step (supporting both own-files and single-file
    /// Protocols), cached by `(dir, step_name, manifest_mtime, manifest_len)` so
    /// steady frames perform no manifest or SQL disk reads.
    fn detect_committed_grid_join(&mut self) -> Option<(PathBuf, String, BrightfieldJoinHeader)> {
        let (dir, step_name) =
            if let Some(model_doc) = self.model.as_ref().filter(|m| m.in_grid.is_some()) {
                let dir = model_doc.doc.protocol.dir.clone();
                let step_name = match self.canvas_holds() {
                    CanvasHolds::View {
                        node,
                        view: NodeView::Grid,
                    } => self
                        .protocol
                        .doc
                        .model
                        .label_of(node)
                        .map(str::to_string)
                        .or_else(|| model_doc.grid_table.clone()),
                    _ => model_doc.grid_table.clone(),
                }?;
                (dir, step_name)
            } else {
                let dir = self
                    .protocol
                    .doc
                    .model
                    .manifest_dir()
                    .map(Path::to_path_buf)
                    .or_else(|| self.protocol.doc.model.source().map(|s| s.dir.clone()))
                    .filter(|d| !d.as_os_str().is_empty())?;
                let step_name = match self.canvas_holds() {
                    CanvasHolds::View {
                        node,
                        view: NodeView::Grid,
                    } => self
                        .protocol
                        .doc
                        .model
                        .node_step(node)
                        .map(str::to_string)
                        .or_else(|| self.protocol.doc.model.label_of(node).map(str::to_string)),
                    _ => None,
                }?;
                (dir, step_name)
            };
        let manifest_meta = std::fs::metadata(dir.join(arc::spec::MANIFEST_FILENAME)).ok();
        let mtime = manifest_meta.as_ref().and_then(|m| m.modified().ok());
        let len = manifest_meta.as_ref().map(|m| m.len());
        if let Some(cached) = self.join_workbench.committed_join_cache.as_ref() {
            if cached.dir == dir
                && cached.step_name == step_name
                && cached.mtime == mtime
                && cached.len == len
            {
                return cached.header.clone().map(|hdr| (dir, step_name, hdr));
            }
        }
        let header = header_from_recorded_step(&dir, &step_name);
        self.join_workbench.committed_join_cache = Some(CommittedJoinCache {
            dir: dir.clone(),
            step_name: step_name.clone(),
            mtime,
            len,
            header: header.clone(),
        });
        header.map(|hdr| (dir, step_name, hdr))
    }

    /// Synchronise the Grid-view Join Profile workbench (for either an active
    /// `join-tables` draft or a committed join step), updating ephemeral filter
    /// predicates and scheduling async profile / sub-grid requests.
    pub(super) fn sync_grid_join_workbench(&mut self, ctx: &egui::Context) -> bool {
        // Case 1: Active Grid `&` (`join-tables`) draft.
        if self.making_uses_join_workbench() {
            self.charts.doc.ephemeral_grid_condition = None;
            if !matches!(
                self.join_workbench.context_key,
                Some(JoinWorkbenchContextKey::GridDraft { .. })
            ) {
                self.sync_join_draft_from_making();
            }
            return self.join_workbench.state.is_some();
        }

        // Case 2: Committed join step on disk.
        let Some((dir, step_name, header)) = self.detect_committed_grid_join() else {
            self.join_workbench.clear_grid_state();
            self.charts.doc.ephemeral_grid_condition = None;
            return false;
        };
        let key = JoinWorkbenchContextKey::GridCommitted {
            dir: dir.clone(),
            step_name: step_name.clone(),
        };
        if self.join_workbench.context_key.as_ref() != Some(&key) {
            let mut state = workbench_state_from_header(&header);
            let initial_cfg = JoinCommitConfig::from_header(&header);
            let override_collapsed = self
                .join_workbench
                .collapsed_overrides
                .get(&(dir.clone(), step_name.clone()))
                .copied();
            if let Some(collapsed) = override_collapsed {
                state.expanded = !collapsed;
                self.join_workbench.default_collapse_applied = true;
            } else {
                // Default collapsed until profile reports unresolved warnings
                // (or immediately expanded if cached profile has warnings).
                state.expanded = false;
                self.join_workbench.default_collapse_applied = false;
            }
            self.join_workbench.state = Some(state);
            self.join_workbench.mode = Some(JoinWorkbenchMode::GridCommitted {
                step_name: step_name.clone(),
                dirty: false,
                schema_warning: None,
            });
            self.join_workbench.context_key = Some(key);
            self.join_workbench.committed_initial_cfg = Some(initial_cfg);
            self.join_workbench.profile_last_key = None;
            self.join_workbench.subgrid_page = None;
            self.join_workbench.subgrid_loading = false;
            self.join_workbench.subgrid_error = None;
            self.join_workbench.subgrid_last_key = None;
        }

        let req_and_tab = self.join_workbench.state.as_ref().map(|s| {
            (
                build_profile_request(s),
                s.effective_tab_mode(s.active_tab),
                s.active_tab,
                build_subgrid_key_filter_where(s),
            )
        });
        if let Some((req, active_mode, active_tab, subgrid_filter)) = req_and_tab {
            let mut cache_key = JoinProfileCacheKey::for_request(&dir, &step_name, &req);
            let run_busy = self.runs_folder(&dir) || self.node_preview.runs_in(&dir);
            let fallback = if !run_busy && cache_key.db_len.is_none() {
                let src = self.typed_source(None);
                cache_key = cache_key.with_fallback_sources(src.as_ref());
                src
            } else {
                None
            };
            if !run_busy && self.join_workbench.profile_last_key.as_ref() != Some(&cache_key) {
                self.join_workbench.profile_last_key = Some(cache_key.clone());
                let cached_hit = self
                    .join_workbench
                    .worker
                    .cached_profile(&cache_key)
                    .cloned();
                let res_opt = if let Some(hit) = cached_hit {
                    Some(hit)
                } else {
                    let hooks = self.preview_hooks();
                    let wake_ctx = ctx.clone();
                    self.join_workbench.worker.request_profile(
                        cache_key.clone(),
                        req.clone(),
                        fallback.clone(),
                        hooks,
                        move || wake_ctx.request_repaint(),
                    )
                };
                if let Some(res) = res_opt {
                    if let Some(state) = self.join_workbench.state.as_mut() {
                        state.loading = false;
                        match res {
                            Ok(cached) => {
                                if !self.join_workbench.default_collapse_applied {
                                    state.expanded = profile_has_any_warning(&cached, state.kind);
                                    self.join_workbench.default_collapse_applied = true;
                                }
                                state.profile = Some(cached);
                                state.error = None;
                            }
                            Err(err) => {
                                state.show_profile_error(err);
                            }
                        }
                    }
                } else if let Some(state) = self.join_workbench.state.as_mut() {
                    state.loading = true;
                }
            }

            if active_mode == TabMode::ReadOnlySubGrid {
                self.charts.doc.ephemeral_grid_condition = None;
                let subgrid_cache_key = SubGridCacheKey {
                    profile_key: cache_key,
                    tab: active_tab,
                    limit: SUBGRID_ROW_LIMIT,
                    filter_where: subgrid_filter,
                };
                if !run_busy
                    && self.join_workbench.subgrid_last_key.as_ref() != Some(&subgrid_cache_key)
                {
                    self.join_workbench.subgrid_last_key = Some(subgrid_cache_key.clone());
                    self.join_workbench.subgrid_error = None;
                    let cached_hit = self
                        .join_workbench
                        .worker
                        .cached_subgrid(&subgrid_cache_key)
                        .cloned();
                    let res_opt = if let Some(hit) = cached_hit {
                        Some(hit)
                    } else {
                        let hooks = self.preview_hooks();
                        let wake_ctx = ctx.clone();
                        self.join_workbench.worker.request_subgrid(
                            subgrid_cache_key,
                            req,
                            fallback,
                            hooks,
                            move || wake_ctx.request_repaint(),
                        )
                    };
                    if let Some(res) = res_opt {
                        self.join_workbench.subgrid_loading = false;
                        match res {
                            Ok(page) => {
                                self.join_workbench.subgrid_page = Some(page);
                                self.join_workbench.subgrid_error = None;
                            }
                            Err(err) => {
                                self.join_workbench.subgrid_error = Some(err);
                            }
                        }
                    } else {
                        self.join_workbench.subgrid_loading = true;
                    }
                }
            } else {
                self.join_workbench.subgrid_last_key = None;
                let output_cols = self.charts.doc.grid_foot().columns.clone();
                let table_info = self.join_workbench.state.as_ref().map(|s| {
                    (
                        s.left_table.clone(),
                        s.right_table.clone(),
                        s.clauses.clone(),
                    )
                });
                let (left_cols, right_cols) = table_info
                    .as_ref()
                    .map(|(l, r, c)| self.join_workbench_table_columns(l, r, c))
                    .unwrap_or_default();
                let pred =
                    self.join_workbench.state.as_ref().and_then(|s| {
                        build_ephemeral_where(s, &output_cols, &left_cols, &right_cols)
                    });
                self.charts.doc.ephemeral_grid_condition = pred;
            }
        }
        self.join_workbench.state.is_some()
    }

    /// Return `(left_columns, right_columns)` for the tables and equality
    /// clauses named by the active Join Profile workbench.
    pub(super) fn join_workbench_table_columns(
        &mut self,
        left_table: &str,
        right_table: &str,
        clauses: &[JoinClause],
    ) -> (Vec<String>, Vec<String>) {
        let mut left = self.columns_for_table_name(left_table);
        let mut right = self.columns_for_table_name(right_table);
        if left.is_empty() {
            if let Some(making) = self.charts.doc.making() {
                if making
                    .draft
                    .on
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case(left_table))
                {
                    left = making.with.columns.clone();
                }
            }
        }
        if right.is_empty() {
            if let Some(making) = self.charts.doc.making() {
                if let Some((_, cols)) = making
                    .with
                    .taken
                    .iter()
                    .chain(making.with.other_tables.iter())
                    .find(|(t, _)| t.eq_ignore_ascii_case(right_table))
                {
                    right = cols.clone();
                }
            }
        }
        for c in clauses {
            if !left.iter().any(|x| x.eq_ignore_ascii_case(&c.left_column)) {
                left.push(c.left_column.clone());
            }
            if !right
                .iter()
                .any(|x| x.eq_ignore_ascii_case(&c.right_column))
            {
                right.push(c.right_column.clone());
            }
        }
        (left, right)
    }

    fn columns_for_table_name(&mut self, table: &str) -> Vec<String> {
        if let Some(model_doc) = &self.model {
            let cols = crate::model_inspector::columns(&model_doc.doc.model, table);
            if !cols.is_empty() {
                return cols;
            }
        }
        let model = &self.protocol.doc.model;
        if let Some(node) = model.node_of_step_table(table) {
            if model.table() == Some(node) {
                let cols: Vec<String> = model
                    .columns()
                    .iter()
                    .filter(|c| !c.is_struct_field())
                    .map(|c| c.column.clone())
                    .collect();
                if !cols.is_empty() {
                    return cols;
                }
            }
        }
        let Some(dir) = self.active_protocol_dir() else {
            return Vec::new();
        };
        let Ok(db) = arc::spec::protocol_db_path(&dir) else {
            return Vec::new();
        };
        if !db.is_file() {
            return Vec::new();
        }
        let meta = std::fs::metadata(&db).ok();
        let db_mtime = meta.as_ref().and_then(|m| m.modified().ok());
        let db_len = meta.as_ref().map(|m| m.len());
        let cache_key = TableColumnsCacheKey {
            dir,
            table_lower: table.to_ascii_lowercase(),
            db_mtime,
            db_len,
        };
        if let Some(cached) = self.join_workbench.table_columns_cache.get(&cache_key) {
            return cached.clone();
        }
        let mut cols = Vec::new();
        if let Ok(conn) = duckdb::Connection::open_in_memory() {
            let esc = db.to_string_lossy().replace('\'', "''");
            if conn
                .execute_batch(&format!(
                    "ATTACH '{esc}' AS __cols (READ_ONLY); USE __cols;"
                ))
                .is_ok()
            {
                let sql = format!("SELECT * FROM {}", quote_ident(table));
                if let Ok(desc) =
                    brightfield_engine::join_profile::describe_query_columns(&conn, &sql)
                {
                    cols = desc.into_iter().map(|(c, _)| c).collect();
                }
            }
        }
        self.join_workbench
            .table_columns_cache
            .insert(cache_key, cols.clone());
        cols
    }

    /// Dispatch actions emitted by the Grid-view Join Profile workbench or tab
    /// bar.
    pub(super) fn apply_grid_join_actions(
        &mut self,
        ctx: &egui::Context,
        actions: Vec<JoinWorkbenchAction>,
    ) {
        for action in actions {
            match action {
                JoinWorkbenchAction::SetKind(_)
                | JoinWorkbenchAction::SetClauses(_)
                | JoinWorkbenchAction::SetAdvancedCondition(_)
                | JoinWorkbenchAction::SetPrefix(_)
                | JoinWorkbenchAction::SetNormalise(_)
                | JoinWorkbenchAction::AddMapping { .. }
                | JoinWorkbenchAction::RemoveMapping { .. }
                | JoinWorkbenchAction::ExcludeValue { .. }
                | JoinWorkbenchAction::RemoveExcludedValue { .. }
                | JoinWorkbenchAction::SetExcludeNulls { .. }
                | JoinWorkbenchAction::UndoAllCleaning => {
                    let changed = self
                        .join_workbench
                        .state
                        .as_mut()
                        .is_some_and(|s| apply_state_edit_action(s, &action));
                    if !changed {
                        continue;
                    }
                    self.join_workbench.profile_last_key = None;
                    self.join_workbench.subgrid_last_key = None;
                    match self.join_workbench.context_key.clone() {
                        Some(JoinWorkbenchContextKey::GridDraft { .. }) => {
                            if let (Some(state), Some(making)) = (
                                self.join_workbench.state.as_ref(),
                                self.charts.doc.making_mut(),
                            ) {
                                sync_state_into_making_draft(state, &mut making.draft);
                            }
                            self.send_draft();
                        }
                        Some(JoinWorkbenchContextKey::GridCommitted { .. }) => {
                            let dirty = self
                                .join_workbench
                                .state
                                .as_ref()
                                .zip(self.join_workbench.committed_initial_cfg.as_ref())
                                .is_some_and(|(s, init)| {
                                    let now = build_commit_config(s, None);
                                    &now != init
                                });
                            if let Some(JoinWorkbenchMode::GridCommitted {
                                dirty: d,
                                schema_warning,
                                ..
                            }) = self.join_workbench.mode.as_mut()
                            {
                                *d = dirty;
                                *schema_warning = None;
                            }
                        }
                        _ => {}
                    }
                    self.join_workbench.subgrid_last_key = None;
                    self.join_workbench.subgrid_page = None;
                    self.join_workbench.subgrid_error = None;
                    ctx.request_repaint();
                }
                JoinWorkbenchAction::ToggleBarFilter(slice) => {
                    let reset_subgrid = self
                        .join_workbench
                        .state
                        .as_mut()
                        .is_some_and(|state| apply_bar_filter_toggle(state, slice));
                    if reset_subgrid {
                        self.join_workbench.subgrid_last_key = None;
                        self.join_workbench.subgrid_page = None;
                        self.join_workbench.subgrid_error = None;
                    }
                    if self.making_uses_join_workbench() {
                        self.send_draft();
                    }
                    ctx.request_repaint();
                }
                JoinWorkbenchAction::ToggleKeyFilter(kf) => {
                    let reset_subgrid = self
                        .join_workbench
                        .state
                        .as_mut()
                        .is_some_and(|state| apply_key_filter_toggle(state, kf));
                    if reset_subgrid {
                        self.join_workbench.subgrid_last_key = None;
                        self.join_workbench.subgrid_page = None;
                        self.join_workbench.subgrid_error = None;
                    }
                    if self.making_uses_join_workbench() {
                        self.send_draft();
                    }
                    ctx.request_repaint();
                }
                JoinWorkbenchAction::SelectTab(tab) => {
                    if let Some(state) = self.join_workbench.state.as_mut() {
                        apply_select_tab(state, tab);
                    }
                    self.join_workbench.subgrid_last_key = None;
                    self.join_workbench.subgrid_page = None;
                    self.join_workbench.subgrid_error = None;
                    if self.making_uses_join_workbench() {
                        self.send_draft();
                    }
                    ctx.request_repaint();
                }
                JoinWorkbenchAction::ToggleExpanded(expanded) => {
                    if let Some(JoinWorkbenchContextKey::GridCommitted { dir, step_name }) =
                        self.join_workbench.context_key.clone()
                    {
                        self.join_workbench
                            .collapsed_overrides
                            .insert((dir, step_name), !expanded);
                        self.join_workbench.default_collapse_applied = true;
                    }
                    ctx.request_repaint();
                }
                JoinWorkbenchAction::CommitDraft => {
                    let _ = self.keep_making(ctx);
                }
                JoinWorkbenchAction::CancelDraft => {
                    self.drop_making_abandoned(ctx);
                }
                JoinWorkbenchAction::ApplyInPlace => {
                    self.apply_committed_join_in_place(ctx, false);
                }
                JoinWorkbenchAction::ConfirmSchemaBreakingApply => {
                    self.apply_committed_join_in_place(ctx, true);
                }
                JoinWorkbenchAction::CancelSchemaBreakingApply => {
                    if let Some(JoinWorkbenchMode::GridCommitted { schema_warning, .. }) =
                        self.join_workbench.mode.as_mut()
                    {
                        *schema_warning = None;
                    }
                    ctx.request_repaint();
                }
                JoinWorkbenchAction::OpenSourceTable(table) => {
                    self.navigate_grid_to_source_table(ctx, &table, false);
                }
                JoinWorkbenchAction::DeduplicateTable(table) => {
                    self.navigate_grid_to_source_table(ctx, &table, true);
                }
                _ => {}
            }
        }
    }

    fn apply_committed_join_in_place(&mut self, ctx: &egui::Context, confirmed: bool) {
        let Some(JoinWorkbenchContextKey::GridCommitted { dir, step_name }) =
            self.join_workbench.context_key.clone()
        else {
            return;
        };
        if self.reference_joins.preview_runs_in(&dir) {
            self.toasts.push(Toast::new(
                Severity::Info,
                "Wait for the reference-join preview to finish, then try again.",
            ));
            ctx.request_repaint();
            return;
        }
        let (cfg, next_initial_cfg) = match self.join_workbench.state.as_ref() {
            Some(state) => (
                build_commit_config(state, Some(step_name.clone())),
                build_commit_config(state, None),
            ),
            None => return,
        };
        if !confirmed {
            match check_rewrite_schema_guard(&dir, &step_name, &cfg) {
                Ok(SchemaGuardResult::Ok) => {}
                Ok(SchemaGuardResult::NeedsConfirmation {
                    removed_columns,
                    affected_steps,
                    affected_charts,
                }) => {
                    let msg = format_schema_guard_warning(
                        &removed_columns,
                        &affected_steps,
                        &affected_charts,
                    );
                    if let Some(JoinWorkbenchMode::GridCommitted { schema_warning, .. }) =
                        self.join_workbench.mode.as_mut()
                    {
                        *schema_warning = Some(msg);
                    }
                    ctx.request_repaint();
                    return;
                }
                Err(err) => {
                    self.toasts.push(Toast::new(
                        Severity::Error,
                        crate::app::ended_as_a_sentence(&err),
                    ));
                    ctx.request_repaint();
                    return;
                }
            }
        }
        let Some(runner) = self
            .runner
            .clone()
            .or_else(|| self.model.as_ref().map(|m| m.doc.runner().clone()))
        else {
            self.toasts.push(Toast::new(
                Severity::Error,
                "Could not rewrite the join: Brightfield cannot run Protocols in this window.",
            ));
            return;
        };
        let model_opt = self.model.as_ref().map(|m| m.doc.model.clone());
        self.join_workbench.worker.drain_dir(&dir);
        self.reference_joins.drain_dir(&dir);
        match rewrite_committed_join(&runner, &dir, model_opt.as_ref(), &step_name, &cfg) {
            Ok((updated_model, _res)) => {
                if let (Some(updated), Some(model_doc)) = (updated_model, self.model.as_mut()) {
                    let _ = model_doc.doc.adopt_model_update(updated);
                    model_doc.invalidate_spine();
                }
                self.charts.doc.versions_mut().invalidate();
                self.join_workbench.invalidate_dir(&dir);
                self.join_workbench.committed_initial_cfg = Some(next_initial_cfg);
                if let Some(JoinWorkbenchMode::GridCommitted {
                    dirty,
                    schema_warning,
                    ..
                }) = self.join_workbench.mode.as_mut()
                {
                    *dirty = false;
                    *schema_warning = None;
                }
                if self.model_behind_grid() {
                    let _ = self.open_model_in_grid(ctx, &Selection::Dataset(step_name.clone()));
                } else {
                    self.adopt_saved_protocol();
                    self.reload_open_model_from_disk(&dir);
                }
                self.toasts.push(Toast::new(
                    Severity::Success,
                    format!("Updated join step {step_name}"),
                ));
                ctx.request_repaint();
            }
            Err(err) => {
                self.toasts.push(Toast::new(
                    Severity::Error,
                    crate::app::ended_as_a_sentence(&err),
                ));
                ctx.request_repaint();
            }
        }
    }

    fn navigate_grid_to_source_table(
        &mut self,
        ctx: &egui::Context,
        table: &str,
        start_deduplicate: bool,
    ) {
        if self.making_uses_join_workbench() {
            self.drop_making_abandoned(ctx);
        }
        self.charts.doc.ephemeral_grid_condition = None;
        if let Some(state) = self.join_workbench.state.as_mut() {
            state.active_tab = JoinGridTab::All;
            state.bar_filter = None;
            state.key_filter = None;
        }
        if start_deduplicate {
            self.join_workbench.pending_deduplicate_table = Some(table.to_string());
        }
        if self.model_behind_grid() {
            let opened = self.open_model_in_grid(ctx, &Selection::Dataset(table.to_string()));
            if opened && start_deduplicate {
                self.join_workbench.pending_deduplicate_table = None;
                let _ = self.start_operation_verb(ctx, "dedupe-rows");
            }
            return;
        }
        if let Some(node) = self.protocol.doc.model.node_of_step_table(table).cloned() {
            self.protocol.doc.model.select_id(node.clone());
            self.canvas_holds = CanvasHolds::View {
                node: node.clone(),
                view: NodeView::Grid,
            };
            if self.protocol.doc.model.table() == Some(&node) && start_deduplicate {
                self.join_workbench.pending_deduplicate_table = None;
                let _ = self.start_operation_verb(ctx, "dedupe-rows");
            }
            ctx.request_repaint();
        }
    }

    /// Record a pending schema-breaking rewrite warning in the Model view
    /// workbench so the analyst confirms before rewriting a stale materialised
    /// join step.
    pub(super) fn set_pending_model_rewrite_warning(
        &mut self,
        rel_name: String,
        step_name: String,
        cfg: JoinCommitConfig,
        warning: String,
    ) {
        self.join_workbench.pending_model_rewrite = Some(PendingModelRewrite {
            rel_name,
            step_name,
            cfg,
            warning,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::join_profile::{ObservedCardinality, ProfileScope};

    /// A cross join is a finished draft with no keys, so its error shows; a
    /// left join with no keys is unfinished, so its error does not.
    #[test]
    fn a_draft_without_keys_shows_its_error_only_when_its_kind_needs_none() {
        for (kind, shown) in [
            (JoinKind::Cross, Some("the read failed")),
            (JoinKind::Left, None),
        ] {
            let mut app =
                MeridianApp::headless(super::super::Boot::empty(), crate::design::Mode::Light);
            app.join_workbench.context_key = Some(JoinWorkbenchContextKey::GridDraft {
                left_table: "a".into(),
                right_table: "b".into(),
            });
            let mut state = JoinWorkbenchState::new("a", "b", kind, Vec::new());
            state.error = Some("an earlier error".into());
            app.join_workbench.state = Some(state);

            app.apply_join_draft_answer(Some(Err("the read failed".into())), None);

            let state = app.join_workbench.state.as_ref().expect("the draft stays");
            assert_eq!(state.error.as_deref(), shown, "{kind:?}");
            assert_eq!(
                app.join_workbench.subgrid_error.as_deref(),
                shown,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn parse_clauses_from_draft_handles_non_ascii_and_quoted_and_conditions() {
        let mut draft = crate::operation_ui::Draft::empty("join-tables");
        draft.set(
            "condition",
            "a.city = 'Zürich' AND c.name = 'Côte d''Ivoire' AND a.note = 'A and B'".to_string(),
        );
        let (clauses, adv) = parse_clauses_from_draft(&draft, "a", "c");
        assert!(clauses.is_empty());
        assert_eq!(
            adv.as_deref(),
            Some("a.city = 'Zürich' AND c.name = 'Côte d''Ivoire' AND a.note = 'A and B'")
        );

        // Simple ASCII equality clauses still decompose cleanly.
        draft.set(
            "condition",
            "orders.country_code = countries.code AND orders.year = countries.yr".to_string(),
        );
        let (clauses, adv) = parse_clauses_from_draft(&draft, "orders", "countries");
        assert!(adv.is_none());
        assert_eq!(
            clauses,
            vec![
                JoinClause {
                    left_column: "country_code".into(),
                    right_column: "code".into(),
                },
                JoinClause {
                    left_column: "year".into(),
                    right_column: "yr".into(),
                },
            ]
        );
    }

    #[test]
    fn profile_has_any_warning_does_not_flag_clean_anti_or_cross_joins() {
        let base = JoinProfile {
            kind: JoinKind::Left,
            scope: ProfileScope::VerifiedFullData,
            cardinality: ObservedCardinality::ManyToOne,
            left_total_rows: 10,
            left_matched_rows: 6,
            left_unmatched_rows: 4,
            left_null_key_rows: 0,
            right_total_rows: 5,
            right_matched_rows: 3,
            right_unmatched_rows: 2,
            right_null_key_rows: 0,
            matched_output_rows: 6,
            output_rows: 4,
            left_extra_rows: 0,
            right_extra_rows: 0,
            matched_fanout_ratio: 1.0,
            left_duplicate_keys: 0,
            right_duplicate_keys: 0,
            left_unmatched_distinct: 2,
            right_unmatched_distinct: 1,
            left_unmatched: Vec::new(),
            right_unmatched: Vec::new(),
            matched_keys: Vec::new(),
            top_duplicate_keys: Vec::new(),
            normalise_recovery_rows: 0,
            is_custom_condition: false,
        };
        assert!(!profile_has_any_warning(&base, JoinKind::Anti));
        assert!(!profile_has_any_warning(&base, JoinKind::Cross));
        assert!(profile_has_any_warning(&base, JoinKind::Left));
        assert!(profile_has_any_warning(&base, JoinKind::Right));
    }

    #[test]
    fn using_layout_non_all_tabs_route_to_exact_subgrid() {
        let using_state = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Left,
            vec![JoinClause::new("code", "code")],
        );
        assert_eq!(
            using_state.effective_tab_mode(JoinGridTab::All),
            TabMode::SurvivingSlice
        );
        assert_eq!(
            using_state.effective_tab_mode(JoinGridTab::Matched),
            TabMode::ReadOnlySubGrid
        );
        assert_eq!(
            using_state.effective_tab_mode(JoinGridTab::LeftUnmatched),
            TabMode::ReadOnlySubGrid
        );
        // Whole-output tabs on USING joins stay SurvivingSlice (INNER/SEMI Matched, ANTI LeftUnmatched).
        let inner_using = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Inner,
            vec![JoinClause::new("code", "code")],
        );
        assert_eq!(
            inner_using.effective_tab_mode(JoinGridTab::Matched),
            TabMode::SurvivingSlice
        );
        let semi_using = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Semi,
            vec![JoinClause::new("code", "code")],
        );
        assert_eq!(
            semi_using.effective_tab_mode(JoinGridTab::Matched),
            TabMode::SurvivingSlice
        );
        let anti_using = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Anti,
            vec![JoinClause::new("code", "code")],
        );
        assert_eq!(
            anti_using.effective_tab_mode(JoinGridTab::LeftUnmatched),
            TabMode::SurvivingSlice
        );

        let on_state = JoinWorkbenchState::new(
            "world_cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        assert_eq!(
            on_state.effective_tab_mode(JoinGridTab::Matched),
            TabMode::SurvivingSlice
        );
        assert_eq!(
            on_state.effective_tab_mode(JoinGridTab::LeftUnmatched),
            TabMode::SurvivingSlice
        );
    }

    #[test]
    fn bar_slice_routes_readonly_tabs_across_both_on_and_using_layouts() {
        // ON-layout LEFT JOIN: RightExcluded maps to RightUnmatched (ReadOnlySubGrid),
        // keeping `bar_filter` set so the bar stays selected and toggles off cleanly.
        let mut on_state = JoinWorkbenchState::new(
            "world_cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        assert!(apply_bar_filter_toggle(
            &mut on_state,
            Some(BarSlice::RightExcluded)
        ));
        assert_eq!(on_state.active_tab, JoinGridTab::RightUnmatched);
        assert_eq!(on_state.bar_filter, Some(BarSlice::RightExcluded));

        // Second click toggles off and returns to `All`.
        assert!(apply_bar_filter_toggle(&mut on_state, None));
        assert_eq!(on_state.active_tab, JoinGridTab::All);
        assert_eq!(on_state.bar_filter, None);

        // USING-layout LEFT JOIN: LeftExcluded also opens LeftUnmatched sub-grid
        // and toggles cleanly back to `All`.
        let mut using_state = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Left,
            vec![JoinClause::new("code", "code")],
        );
        assert!(apply_bar_filter_toggle(
            &mut using_state,
            Some(BarSlice::LeftExcluded)
        ));
        assert_eq!(using_state.active_tab, JoinGridTab::LeftUnmatched);
        assert_eq!(using_state.bar_filter, Some(BarSlice::LeftExcluded));

        assert!(apply_bar_filter_toggle(&mut using_state, None));
        assert_eq!(using_state.active_tab, JoinGridTab::All);
        assert_eq!(using_state.bar_filter, None);
    }

    #[test]
    fn subgrid_key_filter_wraps_source_query_and_filters_matching_rows() {
        let mut state = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Left,
            vec![JoinClause::new("code", "code")],
        );
        state.active_tab = JoinGridTab::LeftUnmatched;
        state.key_filter = Some(KeyFilter {
            side: CleanSide::Left,
            value: Some("UK".to_string()),
            key_values: vec!["UK".to_string()],
            matched: false,
        });

        let pred = build_subgrid_key_filter_where(&state).expect("subgrid filter predicate");
        let req = build_profile_request(&state);
        let sql = crate::join_profile_worker::build_subgrid_sql(
            &req,
            JoinGridTab::LeftUnmatched,
            100,
            Some(&pred),
        )
        .expect("filtered subgrid sql");

        let conn = duckdb::Connection::open_in_memory().expect("open duckdb");
        conn.execute_batch(
            "CREATE TABLE orders (id INT, code VARCHAR); \
             INSERT INTO orders VALUES (1, 'US'), (2, 'UK'), (3, 'UK'), (4, 'DE'); \
             CREATE TABLE codes (code VARCHAR); \
             INSERT INTO codes VALUES ('US');",
        )
        .expect("seed tables");
        let mut stmt = conn.prepare(&sql).expect("prepare");
        let ids: Vec<i32> = stmt
            .query_map([], |r| r.get::<_, i32>(0))
            .expect("query")
            .map(Result::unwrap)
            .collect();
        assert_eq!(ids, vec![2, 3]);

        // With `ignore_case` enabled, clicking a matched key matches both
        // raw case spellings (`UK` and `uk`) in the normalised group.
        let mut norm_state = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Left,
            vec![JoinClause::new("code", "code")],
        );
        norm_state.cleaning.normalise.ignore_case = true;
        norm_state.active_tab = JoinGridTab::Matched;
        norm_state.key_filter = Some(KeyFilter {
            side: CleanSide::Right,
            value: Some("UK".to_string()),
            key_values: vec!["UK".to_string()],
            matched: true,
        });
        let norm_pred =
            build_subgrid_key_filter_where(&norm_state).expect("normalised matched predicate");
        let norm_req = build_profile_request(&norm_state);
        let norm_sql = crate::join_profile_worker::build_subgrid_sql(
            &norm_req,
            JoinGridTab::Matched,
            100,
            Some(&norm_pred),
        )
        .expect("normalised subgrid sql");
        let norm_conn = duckdb::Connection::open_in_memory().expect("open duckdb");
        norm_conn
            .execute_batch(
                "CREATE TABLE orders (id INT, code VARCHAR); \
                 INSERT INTO orders VALUES (1, 'UK'), (2, 'uk'), (3, 'US'); \
                 CREATE TABLE codes (code VARCHAR); \
                 INSERT INTO codes VALUES ('uk'), ('US');",
            )
            .expect("seed normalised tables");
        let mut nstmt = norm_conn.prepare(&norm_sql).expect("prepare");
        let norm_ids: Vec<i32> = nstmt
            .query_map([], |r| r.get::<_, i32>(0))
            .expect("query")
            .map(Result::unwrap)
            .collect();
        assert_eq!(norm_ids, vec![1, 2]);
    }

    #[test]
    fn key_filter_toggle_routes_matched_and_unmatched_keys_without_dead_highlight() {
        // 1. USING LEFT join on Matched tab: clicking a matched key in Column 3
        //    (right side) stays on Matched and filters left source rows instead
        //    of jumping to an empty Right Unmatched tab.
        let mut using_left = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Left,
            vec![JoinClause::new("code", "code")],
        );
        using_left.active_tab = JoinGridTab::Matched;
        assert!(apply_key_filter_toggle(
            &mut using_left,
            Some(KeyFilter {
                side: CleanSide::Right,
                value: Some("US".into()),
                key_values: vec!["US".into()],
                matched: true,
            })
        ));
        assert_eq!(using_left.active_tab, JoinGridTab::Matched);
        assert!(using_left.key_filter.is_some());
        assert!(build_subgrid_key_filter_where(&using_left).is_some());

        // 2. ON LEFT join on Right Unmatched sub-grid: clicking a matched key
        //    in Column 2 switches to Matched rather than Left Unmatched.
        let mut on_left = JoinWorkbenchState::new(
            "world_cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        on_left.active_tab = JoinGridTab::RightUnmatched;
        apply_key_filter_toggle(
            &mut on_left,
            Some(KeyFilter {
                side: CleanSide::Left,
                value: Some("France".into()),
                key_values: vec!["France".into()],
                matched: true,
            }),
        );
        assert_eq!(on_left.active_tab, JoinGridTab::Matched);
        assert!(on_left.key_filter.is_some());

        // 3. SEMI join on Left Unmatched sub-grid: clicking a right-side unmatched
        //    key switches to Right Unmatched and filters it cleanly.
        let mut semi = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Semi,
            vec![JoinClause::new("code", "code")],
        );
        semi.active_tab = JoinGridTab::LeftUnmatched;
        assert!(apply_key_filter_toggle(
            &mut semi,
            Some(KeyFilter {
                side: CleanSide::Right,
                value: Some("JP".into()),
                key_values: vec!["JP".into()],
                matched: false,
            })
        ));
        assert_eq!(semi.active_tab, JoinGridTab::RightUnmatched);
        assert!(build_subgrid_key_filter_where(&semi).is_some());

        // 4. ANTI join on Matched sub-grid: clicking a right-side unmatched key
        //    switches cleanly to Right Unmatched and filters it.
        let mut anti = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Anti,
            vec![JoinClause::new("code", "code")],
        );
        anti.active_tab = JoinGridTab::Matched;
        assert!(apply_key_filter_toggle(
            &mut anti,
            Some(KeyFilter {
                side: CleanSide::Right,
                value: Some("JP".into()),
                key_values: vec!["JP".into()],
                matched: false,
            })
        ));
        assert_eq!(anti.active_tab, JoinGridTab::RightUnmatched);
        assert!(build_subgrid_key_filter_where(&anti).is_some());

        // 5. Clicking a matched key on CROSS (where Matched is Hidden) clears
        //    key_filter instead of leaving a dead highlight.
        let mut cross = JoinWorkbenchState::new("orders", "codes", JoinKind::Cross, vec![]);
        cross.active_tab = JoinGridTab::All;
        assert!(!apply_key_filter_toggle(
            &mut cross,
            Some(KeyFilter {
                side: CleanSide::Left,
                value: Some("US".into()),
                key_values: vec!["US".into()],
                matched: true,
            })
        ));
        assert_eq!(cross.active_tab, JoinGridTab::All);
        assert!(cross.key_filter.is_none());

        // 6. ON-layout LEFT join starting on All: clicking an unmatched right
        //    key or right NULL row opens the Right Unmatched sub-grid rather
        //    than filtering the left-joined output on All.
        let mut on_left_all = JoinWorkbenchState::new(
            "world_cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        on_left_all.active_tab = JoinGridTab::All;
        assert!(apply_key_filter_toggle(
            &mut on_left_all,
            Some(KeyFilter {
                side: CleanSide::Right,
                value: Some("JP".into()),
                key_values: vec!["JP".into()],
                matched: false,
            })
        ));
        assert_eq!(on_left_all.active_tab, JoinGridTab::RightUnmatched);
        assert!(build_subgrid_key_filter_where(&on_left_all).is_some());

        on_left_all.active_tab = JoinGridTab::All;
        assert!(apply_key_filter_toggle(
            &mut on_left_all,
            Some(KeyFilter {
                side: CleanSide::Right,
                value: None,
                key_values: Vec::new(),
                matched: false,
            })
        ));
        assert_eq!(on_left_all.active_tab, JoinGridTab::RightUnmatched);
        assert_eq!(
            build_subgrid_key_filter_where(&on_left_all).as_deref(),
            Some("\"name\" IS NULL")
        );

        // 7. ON-layout LEFT join on `JoinGridTab::All` with `ignore_case`: clicking
        //    matched key 'UK' applies `lower(...)` on the live slice predicate too.
        let mut norm_live = JoinWorkbenchState::new(
            "world_cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        norm_live.cleaning.normalise.ignore_case = true;
        norm_live.active_tab = JoinGridTab::All;
        norm_live.key_filter = Some(KeyFilter {
            side: CleanSide::Left,
            value: Some("UK".into()),
            key_values: vec!["UK".into()],
            matched: true,
        });
        let live_pred = build_key_filter_predicate(
            &norm_live,
            norm_live.key_filter.as_ref().unwrap(),
            &["city".into(), "country".into(), "countries_name".into()],
        )
        .expect("live normalised predicate");
        assert!(
            live_pred.contains("lower("),
            "expected lower(...) in live normalised key filter predicate, got: {live_pred}"
        );

        // 8. Clicking a matched key clears a conflicting `LeftExcluded` bar
        //    filter on `JoinGridTab::All` so the live predicate is non-empty.
        let mut bar_conflict = JoinWorkbenchState::new(
            "world_cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        bar_conflict.active_tab = JoinGridTab::All;
        bar_conflict.bar_filter = Some(BarSlice::LeftExcluded);
        apply_key_filter_toggle(
            &mut bar_conflict,
            Some(KeyFilter {
                side: CleanSide::Left,
                value: Some("France".into()),
                key_values: vec!["France".into()],
                matched: true,
            }),
        );
        assert_eq!(bar_conflict.bar_filter, None);
        assert!(bar_conflict.key_filter.is_some());
    }

    #[test]
    fn select_tab_clears_incompatible_key_filter_on_all_and_live_slices() {
        // ON-layout LEFT join: clicking right NULL key opens RightUnmatched,
        // then clicking `All` clears `key_filter` so left-join NULL padding is
        // not mistaken for right-table NULLs.
        let mut state = JoinWorkbenchState::new(
            "world_cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        apply_key_filter_toggle(
            &mut state,
            Some(KeyFilter {
                side: CleanSide::Right,
                value: None,
                key_values: Vec::new(),
                matched: false,
            }),
        );
        assert_eq!(state.active_tab, JoinGridTab::RightUnmatched);
        assert!(state.key_filter.is_some());

        apply_select_tab(&mut state, JoinGridTab::All);
        assert_eq!(state.active_tab, JoinGridTab::All);
        assert!(
            state.key_filter.is_none(),
            "switching from RightUnmatched NULL key to All must clear key_filter"
        );

        // Unmatched right value carried from RightUnmatched to Matched clears too.
        apply_key_filter_toggle(
            &mut state,
            Some(KeyFilter {
                side: CleanSide::Right,
                value: Some("JP".into()),
                key_values: vec!["JP".into()],
                matched: false,
            }),
        );
        apply_select_tab(&mut state, JoinGridTab::Matched);
        assert!(state.key_filter.is_none());
    }

    #[test]
    fn cleaning_edits_clear_key_filter_and_bar_filter() {
        let mut state = JoinWorkbenchState::new(
            "world_cities",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "name")],
        );
        state.key_filter = Some(KeyFilter {
            side: CleanSide::Left,
            value: Some("U.S.A.".into()),
            key_values: vec!["U.S.A.".into()],
            matched: false,
        });
        state.bar_filter = Some(BarSlice::LeftExcluded);
        assert!(apply_state_edit_action(
            &mut state,
            &JoinWorkbenchAction::AddMapping {
                side: CleanSide::Left,
                mapping: JoinKeyMapping {
                    column: "country".into(),
                    from: "U.S.A.".into(),
                    to: "USA".into(),
                },
            }
        ));
        assert!(state.key_filter.is_none());
        assert!(state.bar_filter.is_none());

        state.key_filter = Some(KeyFilter {
            side: CleanSide::Left,
            value: Some("uk".into()),
            key_values: vec!["uk".into()],
            matched: false,
        });
        assert!(apply_state_edit_action(
            &mut state,
            &JoinWorkbenchAction::SetNormalise(
                brightfield_engine::join_profile::JoinNormaliseFlags {
                    ignore_case: true,
                    ..Default::default()
                }
            )
        ));
        assert!(state.key_filter.is_none());
    }

    #[test]
    fn matched_non_duplicate_key_leaves_duplicates_tab_for_matched() {
        use brightfield_engine::join_profile::{DuplicateKeyEntry, MatchedKeyEntry};

        let mut state = JoinWorkbenchState::new(
            "orders",
            "codes",
            JoinKind::Left,
            vec![JoinClause::new("code", "code")],
        );
        state.profile = Some(JoinProfile {
            kind: JoinKind::Left,
            scope: ProfileScope::VerifiedFullData,
            cardinality: ObservedCardinality::ManyToMany,
            left_total_rows: 3,
            left_matched_rows: 3,
            left_unmatched_rows: 0,
            left_null_key_rows: 0,
            right_total_rows: 3,
            right_matched_rows: 3,
            right_unmatched_rows: 0,
            right_null_key_rows: 0,
            matched_output_rows: 4,
            output_rows: 4,
            left_extra_rows: 1,
            right_extra_rows: 1,
            matched_fanout_ratio: 4.0 / 3.0,
            left_duplicate_keys: 0,
            right_duplicate_keys: 1,
            left_unmatched_distinct: 0,
            right_unmatched_distinct: 0,
            left_unmatched: Vec::new(),
            right_unmatched: Vec::new(),
            matched_keys: vec![
                MatchedKeyEntry {
                    display_value: "US".into(),
                    key_values: vec!["US".into()],
                    left_rows: 1,
                    right_rows: 2,
                    output_rows: 2,
                },
                MatchedKeyEntry {
                    display_value: "FR".into(),
                    key_values: vec!["FR".into()],
                    left_rows: 1,
                    right_rows: 1,
                    output_rows: 1,
                },
            ],
            top_duplicate_keys: vec![DuplicateKeyEntry {
                display_value: "US".into(),
                key_values: vec!["US".into()],
                multiplicity: 2,
                other_side_rows: 1,
                extra_rows: 1,
            }],
            normalise_recovery_rows: 0,
            is_custom_condition: false,
        });

        // Clicking duplicated key 'US' stays on DuplicateKeys.
        state.active_tab = JoinGridTab::DuplicateKeys;
        apply_key_filter_toggle(
            &mut state,
            Some(KeyFilter {
                side: CleanSide::Left,
                value: Some("US".into()),
                key_values: vec!["US".into()],
                matched: true,
            }),
        );
        assert_eq!(state.active_tab, JoinGridTab::DuplicateKeys);
        assert!(build_subgrid_key_filter_where(&state).is_some());

        // Clicking 1:1 matched key 'FR' leaves DuplicateKeys for Matched.
        apply_key_filter_toggle(
            &mut state,
            Some(KeyFilter {
                side: CleanSide::Left,
                value: Some("FR".into()),
                key_values: vec!["FR".into()],
                matched: true,
            }),
        );
        assert_eq!(state.active_tab, JoinGridTab::Matched);
        assert!(build_subgrid_key_filter_where(&state).is_some());
    }
}

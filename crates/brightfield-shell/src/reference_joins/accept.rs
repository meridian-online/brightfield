//! Accepting a suggested reference-dataset join into a Protocol and undoing it.
//!
//! Writes ordinary reproducible `arcform.yaml` steps:
//! - For bundled Natural Earth countries (`naturalearth/countries_110m`,
//!   `naturalearth/country_names`), delegates to [`crate::boundaries::add_countries`]
//!   and joins directly against `countries` or `country_names`.
//! - For hosted datasets from Meridian's open lake, records `http_fetch@1`
//!   (pinned by `sha256`, reusing `arc`'s shared fetch cache), a SQL load step
//!   (`read_parquet(...)`), and a deterministic `LEFT JOIN` step with explicit
//!   normalisation SQL and a leading `-- brightfield-ref-join: <json>` metadata
//!   comment.
//!
//! Existing hosted fetch/load steps are reused only when their operator, URL,
//! output path, digest, and SQL match verbatim; otherwise versioned
//! disambiguated step names and paths are allocated without touching existing
//! steps. Recording failures roll back every mutation recorded so far; once
//! recorded, [`ReferenceJoinWritten`] stays available for user Undo even if a
//! subsequent preview run fails.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use brightfield_ossie::{
    DecidedBy, Evidence, Grade, Model, Relationship, RelationshipMeta, Verified,
};
use serde::{Deserialize, Serialize};

use crate::boundaries::{self, Written as BoundariesWritten};
use crate::operation::{
    record_operator, record_sql_with_metadata, remove_step, StepMetadata, StepRemoval,
    CHANGED_MEANWHILE,
};
use crate::run::Runner;

use super::match_engine::{fetch_cache_holds_sha256, MatchGrade, ReferenceSuggestion};
use super::normalise::NormalisationRule;

/// Download-size threshold (100 MB) at or above which uncached remote datasets
/// ask for explicit confirmation before downloading.
pub const LARGE_REFERENCE_THRESHOLD_BYTES: u64 = 100 * 1024 * 1024;

/// Leading SQL comment prefix carrying Brightfield's reference-join identity
/// metadata JSON (outside `arc`'s `-- generated:` / `-- operation:` namespace).
pub const BRIGHTFIELD_REF_JOIN_HEADER: &str = "-- brightfield-ref-join:";

/// Metadata written on line 1 of every Brightfield-recorded reference join step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceJoinHeader {
    pub source_table: String,
    pub source_column: String,
    pub dataset_id: String,
    pub target_key_column: String,
    pub sha256: String,
    pub normalisation: NormalisationRule,
}

/// Request to accept one [`ReferenceSuggestion`] into a Protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceJoinRequest {
    pub suggestion: ReferenceSuggestion,
    /// Existing columns of `source_table`, used to avoid output column name
    /// collisions without querying DuckDB during recording.
    pub source_columns: Vec<String>,
}

/// Whether accepting `suggestion` requires the calm 100 MB download confirmation
/// sheet right now, re-checking `arc`'s shared fetch cache on disk rather than
/// trusting stale UI state.
#[must_use]
pub fn needs_download_confirmation(suggestion: &ReferenceSuggestion) -> bool {
    if suggestion.bundled || suggestion.download_bytes < LARGE_REFERENCE_THRESHOLD_BYTES {
        return false;
    }
    !fetch_cache_holds_sha256(&suggestion.dataset_sha256)
}

/// Parse [`ReferenceJoinHeader`] from line 1 of a step SQL file, if present.
#[must_use]
pub fn parse_reference_join_header(sql: &str) -> Option<ReferenceJoinHeader> {
    let first = sql.lines().next()?.trim();
    let json = first.strip_prefix(BRIGHTFIELD_REF_JOIN_HEADER)?.trim();
    serde_json::from_str(json).ok()
}

/// Collect recorded reference-join identity keys
/// `(source_table, source_column, dataset_id, target_key_column)` in `dir`'s
/// manifest, lowercased for case-insensitive table/column matching.
#[must_use]
pub fn collect_joined_keys(dir: &Path) -> BTreeSet<(String, String, String, String)> {
    let mut keys = BTreeSet::new();
    let Ok(manifest) = load_manifest(dir) else {
        return keys;
    };
    for step in manifest.top_level_steps() {
        let Some(rel) = step.sql.as_deref() else {
            continue;
        };
        let Ok(sql) = std::fs::read_to_string(dir.join(rel)) else {
            continue;
        };
        let Some(hdr) = parse_reference_join_header(&sql) else {
            continue;
        };
        keys.insert((
            hdr.source_table.to_ascii_lowercase(),
            hdr.source_column.to_ascii_lowercase(),
            hdr.dataset_id,
            hdr.target_key_column.to_ascii_lowercase(),
        ));
    }
    keys
}

/// Whether `dir`'s manifest already records a reference join matching
/// `(source_table, source_column, dataset_id, target_key_column)`.
///
/// Checking the four fields lets an explorer join two different columns of the
/// same table (such as `billing_postcode` and `shipping_postcode`) to the same
/// reference dataset while marking an already-joined column as Already joined.
#[must_use]
pub fn already_joined(
    dir: &Path,
    source_table: &str,
    source_column: &str,
    dataset_id: &str,
    target_key_column: &str,
) -> bool {
    collect_joined_keys(dir).contains(&(
        source_table.to_ascii_lowercase(),
        source_column.to_ascii_lowercase(),
        dataset_id.to_string(),
        target_key_column.to_ascii_lowercase(),
    ))
}

/// Acquisition outcome distinguishing bundled Natural Earth datasets from
/// hosted open-lake datasets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcquisitionResult {
    /// Bundled Natural Earth table (`countries` or `country_names`) written via
    /// [`boundaries::add_countries`].
    Bundled {
        table: String,
        boundaries_written: Option<BoundariesWritten>,
    },
    /// Hosted Parquet dataset acquired through `http_fetch@1` and loaded via a
    /// SQL step.
    Hosted {
        table: String,
        fetch_step: Option<String>,
        load_step: Option<String>,
        out_rel: Option<PathBuf>,
    },
}

impl AcquisitionResult {
    /// DuckDB table name that downstream join SQL reads from.
    #[must_use]
    pub fn table_name(&self) -> &str {
        match self {
            Self::Bundled { table, .. } | Self::Hosted { table, .. } => table,
        }
    }
}

/// Record of the steps, relationships, and Protocol-local files that one
/// reference-join acceptance wrote into a Protocol, enabling
/// [`undo_reference_join`] (and rollback on partial recording failure).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceJoinWritten {
    /// Protocol folder where the steps were written.
    pub dir: PathBuf,
    /// Human-readable label for toast/undo UI (for example `"customers.postcode → Postcodes of England, Scotland and Wales"`).
    pub label: String,
    /// Name of the created join step table.
    pub join_step: String,
    /// Non-bundled steps added by this accept, in recording order (fetch, load, join).
    pub steps: Vec<String>,
    /// Bundled Natural Earth additions when bundled acquisition recorded new steps/files.
    pub boundaries_written: Option<BoundariesWritten>,
    /// Relationships appended to `model.ossie.yaml`, by name.
    pub relationships: Vec<String>,
    /// Protocol-local `data/reference/<file>` paths created for hosted fetches
    /// (deleted on Undo while leaving `~/.arcform/fetch-cache` untouched).
    pub local_data_files: Vec<PathBuf>,
    /// Whether this acceptance created `model.ossie.yaml` where none existed.
    pub made_the_model: bool,
}

impl ReferenceJoinWritten {
    /// Whether nothing was written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
            && self
                .boundaries_written
                .as_ref()
                .is_none_or(BoundariesWritten::is_empty)
            && self.relationships.is_empty()
            && self.local_data_files.is_empty()
            && !self.made_the_model
    }
}

/// Build the complete CTAS SQL statement (with line-1 `-- brightfield-ref-join:`
/// metadata) joining `source_table.source_column` to `target_table.target_key_column`.
///
/// Deduplicates `target_table` on its normalised key using a deterministic
/// tie-breaker ordering across the target key and non-geometry enrichment
/// columns in schema order so reversing conflicting reference rows yields the
/// same output (`accept_hosted_join_preview_determinism_multi_column_versioning_rollback_and_undo`).
#[must_use]
pub fn build_reference_join_sql(
    join_step: &str,
    target_table: &str,
    suggestion: &ReferenceSuggestion,
    source_columns: &[String],
) -> String {
    let header = ReferenceJoinHeader {
        source_table: suggestion.source_table.clone(),
        source_column: suggestion.source_column.clone(),
        dataset_id: suggestion.dataset_id.clone(),
        target_key_column: suggestion.target_key_column.clone(),
        sha256: suggestion.dataset_sha256.clone(),
        normalisation: suggestion.normalisation,
    };
    let header_json = serde_json::to_string(&header).expect("serialising ReferenceJoinHeader");

    let slug = dataset_slug(&suggestion.dataset_id);
    let q_step = quote_ident(join_step);
    let q_src = quote_ident(&suggestion.source_table);
    let q_target = quote_ident(target_table);
    let q_src_col = format!("s.{}", quote_ident(&suggestion.source_column));
    let q_ref_col = quote_ident(&suggestion.target_key_column);

    let norm_src = suggestion.normalisation.duckdb_sql(&q_src_col);
    let norm_ref = suggestion.normalisation.duckdb_sql(&q_ref_col);

    // Deterministic tie-breaker across target key and every non-geometry
    // enrichment column in schema order.
    let mut order_terms = vec![format!("{q_ref_col} ASC NULLS LAST")];
    for col in &suggestion.enrichment_columns {
        if col.eq_ignore_ascii_case("geom") || col.eq_ignore_ascii_case("geometry") {
            continue;
        }
        order_terms.push(format!("{} ASC NULLS LAST", quote_ident(col)));
    }
    let order_by = order_terms.join(", ");

    // Build non-colliding SELECT expressions for enrichment columns.
    let mut used: BTreeSet<String> = source_columns
        .iter()
        .map(|c| c.to_ascii_lowercase())
        .collect();
    // Always treat the source join column as occupied even if source_columns was empty.
    used.insert(suggestion.source_column.to_ascii_lowercase());

    let mut select_items = vec!["s.*".to_string()];
    for col in &suggestion.enrichment_columns {
        let q_col = quote_ident(col);
        let lower = col.to_ascii_lowercase();
        if !used.contains(&lower) {
            used.insert(lower);
            select_items.push(format!("r.{q_col}"));
        } else {
            let alias = free_column_alias(&format!("{slug}_{col}"), &mut used);
            select_items.push(format!("r.{q_col} AS {}", quote_ident(&alias)));
        }
    }

    format!(
        "{BRIGHTFIELD_REF_JOIN_HEADER} {header_json}\n\
         CREATE OR REPLACE TABLE {q_step} AS\n\
         WITH _ref_dedup AS (\n  \
           SELECT *, {norm_ref} AS \"__bf_ref_key\"\n  \
           FROM {q_target}\n  \
           WHERE {q_ref_col} IS NOT NULL\n    \
             AND trim(CAST({q_ref_col} AS VARCHAR)) <> ''\n    \
             AND ({norm_ref}) <> ''\n  \
           QUALIFY row_number() OVER (PARTITION BY {norm_ref} ORDER BY {order_by}) = 1\n\
         )\n\
         SELECT\n  {}\n\
         FROM {q_src} AS s\n\
         LEFT JOIN _ref_dedup AS r\n  \
           ON NULLIF({norm_src}, '') = r.\"__bf_ref_key\"",
        select_items.join(",\n  "),
    )
}

/// Record the ordinary Protocol steps and model relationship for `request` in
/// `dir`.
///
/// Tracks every mutation as it succeeds and immediately rolls back any partial
/// writes if a later recording step or model update fails.
///
/// # Errors
///
/// Returns a clear error message if the manifest cannot be read, a recording
/// command fails, or the model file cannot be updated.
pub fn accept_reference_join(
    runner: &Runner,
    dir: &Path,
    request: &ReferenceJoinRequest,
) -> Result<ReferenceJoinWritten, String> {
    let s = &request.suggestion;
    let manifest = load_manifest(dir)?;
    let taken_steps: BTreeSet<String> = manifest
        .top_level_steps()
        .iter()
        .map(|st| st.name.to_ascii_lowercase())
        .collect();

    let mut written = ReferenceJoinWritten {
        dir: dir.to_path_buf(),
        label: format!(
            "{}.{} \u{2192} {}",
            s.source_table, s.source_column, s.dataset_title
        ),
        join_step: String::new(),
        steps: Vec::new(),
        boundaries_written: None,
        relationships: Vec::new(),
        local_data_files: Vec::new(),
        made_the_model: false,
    };

    // 1. Acquire the reference table (bundled vs hosted).
    let acquisition = match acquire_reference_table(runner, dir, &manifest, s, &mut written) {
        Ok(acq) => acq,
        Err(why) => return Err(rollback_with_reason(runner, dir, &written, &why)),
    };
    let target_table = acquisition.table_name().to_string();

    // 2. Choose a free join step name (disambiguated per column/dataset).
    let slug = dataset_slug(&s.dataset_id);
    let mut all_taken = taken_steps;
    for st in &written.steps {
        all_taken.insert(st.to_ascii_lowercase());
    }
    if let Some(bw) = &written.boundaries_written {
        for st in &bw.steps {
            all_taken.insert(st.to_ascii_lowercase());
        }
    }
    let join_step = disambiguate_join_step(&s.source_table, &s.source_column, &slug, &all_taken);
    written.join_step = join_step.clone();

    // 3. Record the deterministic LEFT JOIN SQL step with `stage: join`.
    let sql = build_reference_join_sql(&join_step, &target_table, s, &request.source_columns);
    let join_meta = StepMetadata {
        stage: Some("join"),
        group: None,
        tags: &[],
    };
    if let Err(why) = record_sql_with_metadata(runner, dir, &sql, &join_step, &join_meta) {
        return Err(rollback_with_reason(runner, dir, &written, &why));
    }
    written.steps.push(join_step.clone());

    // 4. Append a model relationship when `model.ossie.yaml` exists so Model
    //    view and downstream lineage stay consistent.
    if dir.join(crate::discovery::MODEL_FILE).is_file() {
        match append_model_relationship(dir, &join_step, &target_table, s) {
            Ok(Some(rel_name)) => written.relationships.push(rel_name),
            Ok(None) => {}
            Err(why) => return Err(rollback_with_reason(runner, dir, &written, &why)),
        }
    }

    Ok(written)
}

/// Undo the steps, relationships, and Protocol-local data files recorded by
/// [`accept_reference_join`], leaving `arc`'s shared fetch cache untouched.
///
/// # Errors
///
/// Returns an error if `arc` refuses a step removal, the manifest changed
/// meanwhile, or updating `model.ossie.yaml` fails.
pub fn undo_reference_join(
    runner: &Runner,
    dir: &Path,
    written: &ReferenceJoinWritten,
) -> Result<(), String> {
    // 1. Remove non-bundled steps in reverse recording order (join, load, fetch).
    for step in written.steps.iter().rev() {
        match remove_step(runner, dir, step)? {
            StepRemoval::NotPutBack { .. } => return Err(CHANGED_MEANWHILE.to_string()),
            StepRemoval::Removed {
                left_behind: Some(why),
            } => eprintln!("warning: removed step SQL file left behind: {why}"),
            StepRemoval::Removed { left_behind: None } | StepRemoval::Gone => {}
        }
    }

    // 2. Delegate bundled Natural Earth cleanup to `boundaries::undo`.
    if let Some(bw) = &written.boundaries_written {
        if !bw.is_empty() {
            boundaries::undo(runner, dir, bw)?;
        }
    }

    // 3. Remove added relationships from `model.ossie.yaml`.
    if !written.relationships.is_empty() {
        let model_path = dir.join(crate::discovery::MODEL_FILE);
        if let Ok(text) = std::fs::read_to_string(&model_path) {
            let mut model: Model = brightfield_ossie::read(&text)
                .map_err(|e| format!("{}: {e}", model_path.display()))?;
            let before = model.relationships.len();
            model
                .relationships
                .retain(|r| !written.relationships.contains(&r.name));
            if model.relationships.len() != before {
                let updated = brightfield_ossie::write(&model);
                crate::discovery::write_model_file(dir, &updated)?;
                brightfield_protocol::HistoryStore::Arcform.refresh_latest_model(dir);
            }
        }
    }

    // 4. Delete Protocol-local copied Parquet files under `data/reference/`
    //    (leaving `~/.arcform/fetch-cache` untouched).
    for rel in &written.local_data_files {
        let full = dir.join(rel);
        let _ = std::fs::remove_file(&full);
        // Remove sidecar `.arcmeta` file if `http_fetch@1` wrote one beside it.
        let mut sidecar = full.as_os_str().to_os_string();
        sidecar.push(".arcmeta");
        let _ = std::fs::remove_file(PathBuf::from(sidecar));
    }
    let ref_dir = dir.join("data").join("reference");
    let _ = std::fs::remove_dir(&ref_dir);
    let data_dir = dir.join("data");
    let _ = std::fs::remove_dir(&data_dir);

    Ok(())
}

fn rollback_with_reason(
    runner: &Runner,
    dir: &Path,
    written: &ReferenceJoinWritten,
    primary_err: &str,
) -> String {
    if written.is_empty() {
        return primary_err.to_string();
    }
    match undo_reference_join(runner, dir, written) {
        Ok(()) => format!("{primary_err} (rolled back partial changes)"),
        Err(rollback_err) => format!(
            "{primary_err}; automatic rollback also failed ({rollback_err}). \
             Added steps that may remain: {}",
            written.steps.join(", ")
        ),
    }
}

fn acquire_reference_table(
    runner: &Runner,
    dir: &Path,
    manifest: &arc::spec::Manifest,
    suggestion: &ReferenceSuggestion,
    written: &mut ReferenceJoinWritten,
) -> Result<AcquisitionResult, String> {
    if suggestion.bundled {
        let target_table = if suggestion.dataset_id == "naturalearth/country_names" {
            boundaries::COUNTRY_NAMES
        } else {
            boundaries::COUNTRIES
        };
        let before = boundaries::before(dir)?;
        boundaries::add_countries(runner, dir)?;
        let bw = boundaries::written_since(dir, &before)?;
        let stored = (!bw.is_empty()).then_some(bw);
        written.boundaries_written = stored.clone();
        return Ok(AcquisitionResult::Bundled {
            table: target_table.to_string(),
            boundaries_written: stored,
        });
    }

    let slug = dataset_slug(&suggestion.dataset_id);
    let sha8 = &suggestion.dataset_sha256[..suggestion.dataset_sha256.len().min(8)];

    // Check if an existing fetch step already fetches this exact (url, sha256)
    // into a `data/reference/*.parquet` path.
    if let Some((existing_out, existing_load)) = find_matching_hosted_acquisition(
        dir,
        manifest,
        &suggestion.dataset_url,
        &suggestion.dataset_sha256,
    ) {
        if let Some(load_name) = existing_load {
            return Ok(AcquisitionResult::Hosted {
                table: load_name,
                fetch_step: None,
                load_step: None,
                out_rel: None,
            });
        }
        // Fetch exists with matching URL + digest, but no matching load step yet.
        let load_name = free_step_name(manifest, &written.steps, &format!("ref_{slug}"), sha8);
        let load_sql = load_parquet_sql(&existing_out);
        let meta = StepMetadata {
            stage: Some("acquire"),
            group: None,
            tags: &[],
        };
        record_sql_with_metadata(runner, dir, &load_sql, &load_name, &meta)?;
        written.steps.push(load_name.clone());
        return Ok(AcquisitionResult::Hosted {
            table: load_name.clone(),
            fetch_step: None,
            load_step: Some(load_name),
            out_rel: None,
        });
    }

    // Allocate non-colliding fetch step name, output path, and load step name.
    // If the plain slug is occupied by an incompatible step or file (such as an
    // older digest or an analyst-authored step), disambiguate with `_<sha8>`.
    let (fetch_name, out_rel, load_name) = allocate_hosted_names(dir, manifest, &slug, sha8);
    let out_str = out_rel.to_string_lossy().replace('\\', "/");

    let with_val = serde_json::json!({
        "url": suggestion.dataset_url,
        "out": out_str,
        "sha256": suggestion.dataset_sha256,
    });
    let desc = format!(
        "Fetch {} ({}) from Meridian's open lake",
        suggestion.dataset_title,
        suggestion.licence_label()
    );
    record_operator(
        runner,
        dir,
        "http_fetch@1",
        &fetch_name,
        &with_val,
        Some(&desc),
    )?;
    written.steps.push(fetch_name.clone());
    written.local_data_files.push(out_rel.clone());

    let load_sql = load_parquet_sql(&out_str);
    let load_meta = StepMetadata {
        stage: Some("acquire"),
        group: None,
        tags: &[],
    };
    record_sql_with_metadata(runner, dir, &load_sql, &load_name, &load_meta)?;
    written.steps.push(load_name.clone());

    Ok(AcquisitionResult::Hosted {
        table: load_name.clone(),
        fetch_step: Some(fetch_name),
        load_step: Some(load_name),
        out_rel: Some(out_rel),
    })
}

/// Find an existing `http_fetch@1` step matching exact `(url, sha256)` and, if
/// present after that fetch step, a SQL step whose body is verbatim
/// `SELECT * FROM read_parquet('<out>')` (ignoring leading `--` comments and an
/// optional `CREATE OR REPLACE TABLE <step.name> AS` header).
fn find_matching_hosted_acquisition(
    dir: &Path,
    manifest: &arc::spec::Manifest,
    want_url: &str,
    want_sha256: &str,
) -> Option<(String, Option<String>)> {
    let mut matched_fetch: Option<(usize, String)> = None;
    for (idx, step) in manifest.top_level_steps().iter().enumerate() {
        let Some(op) = step.op.as_deref() else {
            continue;
        };
        if op != "http_fetch@1" && op != "http_fetch" {
            continue;
        }
        let Some(with) = step.with.as_ref() else {
            continue;
        };
        let url = with.get("url").and_then(serde_yaml::Value::as_str);
        let sha = with.get("sha256").and_then(serde_yaml::Value::as_str);
        let out = with.get("out").and_then(serde_yaml::Value::as_str);
        if let Some(out) = out.filter(|_| {
            url == Some(want_url) && sha.is_some_and(|s| s.eq_ignore_ascii_case(want_sha256))
        }) {
            matched_fetch = Some((idx, out.to_string()));
            break;
        }
    }
    let (fetch_idx, out) = matched_fetch?;
    let want_select = load_parquet_sql(&out);
    let load_step = manifest.top_level_steps()[fetch_idx + 1..]
        .iter()
        .find_map(|step| {
            let rel = step.sql.as_deref()?;
            let sql = std::fs::read_to_string(dir.join(rel)).ok()?;
            sql_is_verbatim_raw_load(&sql, &step.name, &want_select).then(|| step.name.clone())
        });
    Some((out, load_step))
}

/// Whether `sql` is verbatim `want_select` after stripping leading `--` comment
/// lines, an optional `CREATE OR REPLACE TABLE <step_name> AS` header (quoted
/// or unquoted), and trailing whitespace or semicolons.
fn sql_is_verbatim_raw_load(sql: &str, step_name: &str, want_select: &str) -> bool {
    let body_lines: Vec<&str> = sql
        .lines()
        .skip_while(|line| {
            let t = line.trim();
            t.is_empty() || t.starts_with("--")
        })
        .collect();
    let body = body_lines.join("\n");
    let trimmed = body.trim().trim_end_matches(';').trim();
    if trimmed == want_select {
        return true;
    }
    let quoted_header = format!("CREATE OR REPLACE TABLE {} AS", quote_ident(step_name));
    let bare_header = format!("CREATE OR REPLACE TABLE {step_name} AS");
    for header in [&quoted_header, &bare_header] {
        if let (Some(prefix), Some(after)) =
            (trimmed.get(..header.len()), trimmed.get(header.len()..))
        {
            if prefix.eq_ignore_ascii_case(header)
                && after.chars().next().is_some_and(char::is_whitespace)
                && after.trim() == want_select
            {
                return true;
            }
        }
    }
    false
}

fn allocate_hosted_names(
    dir: &Path,
    manifest: &arc::spec::Manifest,
    slug: &str,
    sha8: &str,
) -> (String, PathBuf, String) {
    let step_taken = |name: &str| {
        manifest
            .top_level_steps()
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(name))
    };
    let out_taken = |rel: &str| {
        dir.join(rel).exists()
            || manifest.top_level_steps().iter().any(|s| {
                s.with
                    .as_ref()
                    .and_then(|w| w.get("out"))
                    .and_then(serde_yaml::Value::as_str)
                    == Some(rel)
            })
    };

    let base_fetch = format!("fetch_{slug}");
    let base_out = format!("data/reference/{slug}.parquet");
    let base_load = format!("ref_{slug}");
    if !step_taken(&base_fetch) && !step_taken(&base_load) && !out_taken(&base_out) {
        return (base_fetch, PathBuf::from(base_out), base_load);
    }

    let ver_fetch = format!("fetch_{slug}_{sha8}");
    let ver_out = format!("data/reference/{slug}_{sha8}.parquet");
    let ver_load = format!("ref_{slug}_{sha8}");
    if !step_taken(&ver_fetch) && !step_taken(&ver_load) && !out_taken(&ver_out) {
        return (ver_fetch, PathBuf::from(ver_out), ver_load);
    }

    for n in 2usize.. {
        let f = format!("fetch_{slug}_{sha8}_{n}");
        let o = format!("data/reference/{slug}_{sha8}_{n}.parquet");
        let l = format!("ref_{slug}_{sha8}_{n}");
        if !step_taken(&f) && !step_taken(&l) && !out_taken(&o) {
            return (f, PathBuf::from(o), l);
        }
    }
    unreachable!("finite manifest steps")
}

fn free_step_name(
    manifest: &arc::spec::Manifest,
    extra_taken: &[String],
    base: &str,
    sha8: &str,
) -> String {
    let is_taken = |name: &str| {
        manifest
            .top_level_steps()
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(name))
            || extra_taken.iter().any(|s| s.eq_ignore_ascii_case(name))
    };
    if !is_taken(base) {
        return base.to_string();
    }
    let versioned = format!("{base}_{sha8}");
    if !is_taken(&versioned) {
        return versioned;
    }
    for n in 2usize.. {
        let cand = format!("{base}_{sha8}_{n}");
        if !is_taken(&cand) {
            return cand;
        }
    }
    unreachable!()
}

fn disambiguate_join_step(
    source_table: &str,
    source_column: &str,
    slug: &str,
    taken: &BTreeSet<String>,
) -> String {
    let base = sanitize_ident(&format!("{source_table}_{slug}"));
    if !taken.contains(&base.to_ascii_lowercase()) {
        return base;
    }
    let with_col = sanitize_ident(&format!("{source_table}_{source_column}_{slug}"));
    if !taken.contains(&with_col.to_ascii_lowercase()) {
        return with_col;
    }
    for n in 2usize.. {
        let cand = format!("{with_col}_{n}");
        if !taken.contains(&cand.to_ascii_lowercase()) {
            return cand;
        }
    }
    unreachable!()
}

fn load_parquet_sql(rel_path: &str) -> String {
    let escaped = rel_path.replace('\'', "''");
    format!("SELECT * FROM read_parquet('{escaped}')")
}

fn append_model_relationship(
    dir: &Path,
    join_step: &str,
    target_table: &str,
    suggestion: &ReferenceSuggestion,
) -> Result<Option<String>, String> {
    let path = dir.join(crate::discovery::MODEL_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut model: Model =
        brightfield_ossie::read(&text).map_err(|e| format!("{}: {e}", path.display()))?;

    let from_cols = vec![suggestion.source_column.clone()];
    let to_cols = vec![suggestion.target_key_column.clone()];
    if model.relationships.iter().any(|r| {
        r.from == join_step
            && r.to == target_table
            && r.from_columns == from_cols
            && r.to_columns == to_cols
    }) {
        return Ok(None);
    }

    let taken = |n: &str| {
        model
            .relationships
            .iter()
            .chain(&model.meta.rejected)
            .any(|r| r.name == n)
    };
    let mut rel_name = sanitize_ident(&format!("{join_step}_{target_table}"));
    if taken(&rel_name) {
        let base = rel_name.clone();
        let mut n = 2usize;
        while taken(&format!("{base}_{n}")) {
            n += 1;
        }
        rel_name = format!("{base}_{n}");
    }

    let mut other = serde_json::Map::new();
    other.insert(
        "source_column".to_string(),
        suggestion.source_column.clone().into(),
    );
    other.insert(
        "reference_dataset".to_string(),
        suggestion.dataset_id.clone().into(),
    );
    other.insert(
        "licence".to_string(),
        suggestion.licence_spdx.clone().into(),
    );
    if !suggestion.attribution.is_empty() {
        other.insert(
            "attribution".to_string(),
            suggestion.attribution.clone().into(),
        );
    }

    let grade = match suggestion.grade {
        MatchGrade::Likely => Grade::Likely,
        MatchGrade::Possible => Grade::Possible,
    };

    model.relationships.push(Relationship {
        name: rel_name.clone(),
        from: join_step.to_string(),
        to: target_table.to_string(),
        from_columns: from_cols,
        to_columns: to_cols,
        meta: RelationshipMeta {
            grade,
            evidence: Evidence {
                value_overlap: suggestion.overlap,
                orphans: suggestion
                    .sample_distinct
                    .saturating_sub(suggestion.matched_distinct) as u64,
                child_rows: suggestion.sample_distinct as u64,
                parent_duplicates: 0,
                child_type: None,
                parent_type: None,
                types_agree: true,
                name_similarity: 0.0,
                other: serde_json::Map::new(),
            },
            cardinality: "N:1".to_string(),
            verified: Verified::Sample,
            decided_by: DecidedBy::Analyst,
            warning: None,
            materialised_step: Some(join_step.to_string()),
            join_kind: Some("left".to_string()),
            prefix: None,
            left_clean_step: None,
            right_clean_step: None,
            key_cleaning: None,
            other,
        },
        other_extensions: Vec::new(),
        extras: std::collections::BTreeMap::new(),
    });

    let updated = brightfield_ossie::write(&model);
    crate::discovery::write_model_file(dir, &updated)?;
    brightfield_protocol::HistoryStore::Arcform.refresh_latest_model(dir);
    Ok(Some(rel_name))
}

fn load_manifest(dir: &Path) -> Result<arc::spec::Manifest, String> {
    arc::spec::Manifest::load(dir).map_err(|e| format!("could not load arcform.yaml: {e}"))
}

fn dataset_slug(dataset_id: &str) -> String {
    sanitize_ident(&dataset_id.replace('/', "_"))
}

fn sanitize_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "ref".to_string()
    } else if trimmed.as_bytes()[0].is_ascii_digit() {
        format!("r_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

fn free_column_alias(base: &str, used: &mut BTreeSet<String>) -> String {
    if !used.contains(&base.to_ascii_lowercase()) {
        used.insert(base.to_ascii_lowercase());
        return base.to_string();
    }
    for n in 2usize.. {
        let cand = format!("{base}_{n}");
        if !used.contains(&cand.to_ascii_lowercase()) {
            used.insert(cand.to_ascii_lowercase());
            return cand;
        }
    }
    unreachable!()
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reference_joins::match_engine::MatchVerification;

    fn sample_suggestion(normalisation: NormalisationRule) -> ReferenceSuggestion {
        ReferenceSuggestion {
            source_table: "customers".to_string(),
            source_column: "postcode".to_string(),
            dataset_id: "ons/postcodes_gb".to_string(),
            dataset_title: "Postcodes of England, Scotland and Wales".to_string(),
            dataset_url: "https://openlake.meridian.online/ons/postcodes_gb.parquet".to_string(),
            dataset_sha256: "a".repeat(64),
            target_table_name: "ons.postcodes_gb".to_string(),
            target_key_column: "postcode".to_string(),
            normalisation,
            coarsened: false,
            tidying_note: Some("tidies postcode spacing and case".to_string()),
            sample_distinct: 4,
            matched_distinct: 4,
            overlap: 1.0,
            grade: MatchGrade::Likely,
            verification: MatchVerification::ExactLocal,
            enrichment_columns: vec![
                "latitude".to_string(),
                "longitude".to_string(),
                "region".to_string(),
            ],
            licence_spdx: "OGL-UK-3.0".to_string(),
            licence_title: "Open Government Licence v3.0".to_string(),
            attribution: "Contains OS data".to_string(),
            download_bytes: 52_000_000,
            bundled: false,
            cached_locally: false,
            has_geometry: false,
        }
    }

    #[test]
    fn join_sql_header_round_trips_and_tie_breaker_is_order_independent() {
        let suggestion = sample_suggestion(NormalisationRule::GbPostcode);
        let sql = build_reference_join_sql(
            "customers_ons_postcodes_gb",
            "ref_ons_postcodes_gb",
            &suggestion,
            &[
                "id".to_string(),
                "postcode".to_string(),
                "region".to_string(),
            ],
        );
        let parsed = parse_reference_join_header(&sql).expect("header parses");
        assert_eq!(parsed.source_table, "customers");
        assert_eq!(parsed.source_column, "postcode");
        assert_eq!(parsed.dataset_id, "ons/postcodes_gb");
        assert_eq!(parsed.target_key_column, "postcode");
        // Colliding `region` column is aliased instead of clobbering source `region`.
        assert!(sql.contains("r.\"region\" AS \"ons_postcodes_gb_region\""));

        // Execute the exact generated SQL in DuckDB with conflicting duplicate
        // reference rows in both forward and reversed insertion order and prove
        // identical deterministic output.
        let run_with_order = |reverse: bool| -> Vec<(i64, String, Option<String>)> {
            let conn = duckdb::Connection::open_in_memory().expect("duckdb");
            conn.execute_batch(
                "CREATE TABLE customers (id INTEGER, postcode VARCHAR, region VARCHAR); \
                 INSERT INTO customers VALUES (1, 'sw1a1aa', 'UserRegion'), (2, 'UNKNOWN', 'UserRegion'); \
                 CREATE TABLE ref_ons_postcodes_gb (postcode VARCHAR, latitude DOUBLE, longitude DOUBLE, region VARCHAR);",
            )
            .unwrap();
            if reverse {
                conn.execute_batch(
                    "INSERT INTO ref_ons_postcodes_gb VALUES \
                     ('SW1A 1AA', 51.501, -0.141, 'Westminster-B'), \
                     ('SW1A 1AA', 51.500, -0.142, 'Westminster-A');",
                )
                .unwrap();
            } else {
                conn.execute_batch(
                    "INSERT INTO ref_ons_postcodes_gb VALUES \
                     ('SW1A 1AA', 51.500, -0.142, 'Westminster-A'), \
                     ('SW1A 1AA', 51.501, -0.141, 'Westminster-B');",
                )
                .unwrap();
            }
            conn.execute_batch(&sql).unwrap();
            let mut stmt = conn
                .prepare("SELECT id, postcode, ons_postcodes_gb_region FROM customers_ons_postcodes_gb ORDER BY id")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };

        let forward = run_with_order(false);
        let reversed = run_with_order(true);
        assert_eq!(
            forward, reversed,
            "reversing conflicting reference rows must yield identical output"
        );
        assert_eq!(forward.len(), 2, "LEFT JOIN preserves unmatched row");
        assert_eq!(forward[0].2.as_deref(), Some("Westminster-A"));
        assert_eq!(forward[1].2, None);
    }

    #[test]
    fn large_confirmation_checks_threshold_and_bundled_flag() {
        let mut s = sample_suggestion(NormalisationRule::UpperTrim);
        s.download_bytes = 50_000_000;
        assert!(!needs_download_confirmation(&s));

        s.download_bytes = 148_000_000;
        s.dataset_sha256 = "f".repeat(64);
        assert!(needs_download_confirmation(&s));

        s.bundled = true;
        assert!(!needs_download_confirmation(&s));
    }

    #[test]
    fn raw_load_matcher_rejects_transformed_union_and_accepts_verbatim_ctas() {
        let want = load_parquet_sql("data/reference/ons_postcodes_gb.parquet");
        assert!(sql_is_verbatim_raw_load(
            &format!("-- generated\n{want};"),
            "ref_ons_postcodes_gb",
            &want
        ));
        assert!(sql_is_verbatim_raw_load(
            &format!("CREATE OR REPLACE TABLE \"ref_ons_postcodes_gb\" AS\n{want}"),
            "ref_ons_postcodes_gb",
            &want
        ));
        assert!(!sql_is_verbatim_raw_load(
            &format!("SELECT * FROM custom_postcodes UNION ALL {want}"),
            "ref_ons_postcodes_gb",
            &want
        ));
        // Multi-byte UTF-8 character straddling `header.len()` must not panic.
        let step_name = "ref_ons_postcodes_gb";
        let header_len = format!("CREATE OR REPLACE TABLE {step_name} AS").len();
        let pad = "a".repeat(header_len.saturating_sub(1));
        assert!(!sql_is_verbatim_raw_load(
            &format!("{pad}£{want}"),
            step_name,
            &want
        ));
    }
}
